//! Tool handlers. Each returns the tool's text and whether it is an error; the server wraps that
//! into a tool result.

use crate::messages;
use client::{Client, RequestError};
use jiff::Timestamp;
use proto::workflows::WorkflowWarning;
use proto::{CreateTaskRequest, Reply, Request, StepInfo, TaskInfo};
use std::collections::BTreeMap;
use std::time::Duration;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// A tool's outcome: `Ok(text)` or a tool-level error message.
pub type Outcome = Result<String, String>;

/// Serializes a result with the held MCP encoder.
fn json_result<T: Serialize>(v: &T) -> Outcome {
    proto::json::mcp_json(v).map_err(|e| messages::failed_to_serialize(&e.to_string()))
}

/// Decodes the call's arguments; a value of the wrong type fails as `failed to bind arguments:
/// <cause>`.
fn bind<T: for<'de> Deserialize<'de>>(args: Option<Map<String, Value>>) -> Result<T, String> {
    serde_json::from_value(Value::Object(args.unwrap_or_default()))
        .map_err(|e| messages::failed_to_bind(&e.to_string()))
}

/// The daemon's message for a failed request.
fn cause(e: RequestError) -> String {
    e.to_string()
}

async fn task_request(client: &Client, req: Request) -> Result<TaskInfo, String> {
    match client.request(req).await.map_err(cause)? {
        Reply::Task { task } => Ok(*task),
        _ => Err(proto::messages::UNEXPECTED_REPLY.to_owned()),
    }
}

/// A task request whose reply may carry a submitted definition's warnings.
async fn warned_task_request(client: &Client, req: Request) -> Result<(TaskInfo, Vec<WorkflowWarning>), String> {
    match client.request(req).await.map_err(cause)? {
        Reply::Task { task } => Ok((*task, Vec::new())),
        Reply::TaskWarned { task, warnings } => Ok((*task, warnings)),
        _ => Err(proto::messages::UNEXPECTED_REPLY.to_owned()),
    }
}

/// Task information with a `warnings` array beside its fields, left out when empty.
#[derive(Serialize)]
struct WarnedTask<'a> {
    #[serde(flatten)]
    task: &'a TaskInfo,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    warnings: Vec<WorkflowWarning>,
}

async fn list_request(client: &Client, req: Request) -> Result<Vec<TaskInfo>, String> {
    match client.request(req).await.map_err(cause)? {
        Reply::TaskList { tasks } => Ok(tasks),
        _ => Err(proto::messages::UNEXPECTED_REPLY.to_owned()),
    }
}

/// A `not_before` value: trimmed RFC3339, normalized to UTC.
fn parse_not_before(raw: &str) -> Result<Timestamp, String> {
    raw.trim()
        .parse::<Timestamp>()
        .map_err(|_| messages::invalid_not_before(raw))
}

/// The project a call targets. Runs off the runtime because it reads the file system.
async fn resolve_project_path(explicit: String) -> Result<PathBuf, String> {
    let resolved = tokio::task::spawn_blocking(move || {
        if !explicit.is_empty() {
            return config::canonical_path(std::path::Path::new(&explicit))
                .map_err(|e| messages::invalid_project_path(&domain::text::os_error(&e)));
        }
        let cwd = std::env::current_dir().map_err(|e| messages::no_current_dir(&domain::text::os_error(&e)))?;
        match config::find_project_root(&cwd) {
            Ok(Some((root, _))) => Ok(root),
            Ok(None) => Err(messages::no_project(&cwd)),
            Err(e) => Err(messages::resolve_root_failed(&cwd, &domain::text::os_error(&e))),
        }
    })
    .await;
    resolved.map_err(|e| messages::no_current_dir(&e.to_string()))?
}

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
struct CreateTaskArgs {
    input: String,
    project_path: String,
    title: String,
    slug: String,
    workflow: String,
    workflow_yaml: String,
    workflow_overlay: String,
    priority: String,
    branch_name: String,
    target_branch: String,
    checkout_branch: String,
    worktree: Option<bool>,
    workdir: String,
    tmux_direct: bool,
    images: Vec<String>,
    blocked_by: Vec<i64>,
    follow_up_of: Option<i64>,
    track: String,
    not_before: String,
    wait_for_ready: bool,
}

/// How long `wait_for_ready` waits.
const READY_WAIT: Duration = Duration::from_secs(45);
/// How often `wait_for_ready` re-reads the task.
const READY_POLL: Duration = Duration::from_millis(100);

/// Whether a created task is ready: past `init` for a tmux-direct task, otherwise a resolved
/// branch, a checkout branch or no worktree.
fn is_ready(task: &TaskInfo, tmux_direct: bool) -> bool {
    if task.status == "init" {
        return false;
    }
    tmux_direct || !task.branch.is_empty() || !task.checkout_branch.is_empty() || !task.worktree
}

/// Re-reads the task until it is ready or the wait ends; on timeout the
/// original response stands. The daemon sends no change events, so this polls.
async fn wait_ready(client: &Client, created: TaskInfo, tmux_direct: bool) -> TaskInfo {
    let deadline = tokio::time::Instant::now() + READY_WAIT;
    while tokio::time::Instant::now() < deadline {
        if let Ok(task) = task_request(client, Request::GetTask { task_id: created.id }).await
            && is_ready(&task, tmux_direct)
        {
            return task;
        }
        tokio::time::sleep(READY_POLL).await;
    }
    created
}

/// `create_task`.
pub async fn create_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: CreateTaskArgs = bind(args)?;
    if args.workflow.is_empty() && args.workflow_yaml.trim().is_empty() && !args.tmux_direct {
        return Err(messages::WORKFLOW_REQUIRED.to_owned());
    }
    let not_before = match args.not_before.as_str() {
        "" => None,
        raw => Some(parse_not_before(raw)?),
    };
    let project_path = resolve_project_path(args.project_path).await?;
    let tmux_direct = args.tmux_direct;
    let wait_for_ready = args.wait_for_ready;
    let req = CreateTaskRequest {
        title: args.title,
        slug: args.slug,
        input: args.input,
        workflow: args.workflow,
        workflow_yaml: args.workflow_yaml,
        workflow_overlay: args.workflow_overlay,
        priority: args.priority,
        branch_name: args.branch_name,
        target_branch: args.target_branch,
        checkout_branch: args.checkout_branch,
        project_path: project_path.to_string_lossy().into_owned(),
        worktree: args.worktree,
        workdir: args.workdir,
        tmux_direct: args.tmux_direct,
        images: args.images,
        track: args.track,
        blocked_by: args.blocked_by,
        follow_up_of: args.follow_up_of,
        not_before: not_before.map(|t| t.to_string()),
        ..CreateTaskRequest::default()
    };
    let (task, warnings) = warned_task_request(client, Request::CreateTask(Box::new(req)))
        .await
        .map_err(|e| messages::create_failed(&e))?;
    let task = if wait_for_ready && !is_ready(&task, tmux_direct) {
        wait_ready(client, task, tmux_direct).await
    } else {
        task
    };
    json_result(&WarnedTask { task: &task, warnings })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GetTaskArgs {
    task_id: i64,
    include_steps: bool,
    include_step_outputs: bool,
    include_step_passes: bool,
    tail_output: i64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListWorkflowsArgs {
    project_path: String,
}

/// `list_workflows`.
pub async fn list_workflows(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: ListWorkflowsArgs = bind(args)?;
    let project_path = resolve_project_path(args.project_path).await?;
    let req = Request::ListWorkflows { project_path: project_path.to_string_lossy().into_owned() };
    match client.request(req).await {
        Ok(Reply::Workflows { list }) => json_result(&list),
        Ok(_) => Err(messages::list_workflows_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::list_workflows_failed(&cause(e))),
    }
}

/// `get_task`'s result; sections not asked for are absent.
#[derive(Serialize)]
struct GetTaskResult {
    task: TaskInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    steps: Option<Vec<StepInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    step_outputs: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    step_passes: Option<BTreeMap<String, Vec<proto::wire::StepPassInfo>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<TaskOutput>,
}

/// The `output` section. The lines always come from the task log, and `source` names that source.
#[derive(Serialize)]
struct TaskOutput {
    source: &'static str,
    lines: Vec<String>,
    total_lines: i64,
}

/// `get_task`. The reply carries no fanout section.
pub async fn get_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: GetTaskArgs = bind(args)?;
    if args.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    let task = task_request(client, Request::GetTask { task_id: args.task_id })
        .await
        .map_err(|e| messages::get_failed(&e))?;
    let steps = if args.include_steps {
        match client.request(Request::GetTaskSteps { task_id: args.task_id }).await {
            Ok(Reply::Steps { steps }) => Some(steps),
            Ok(_) => return Err(messages::get_steps_failed(proto::messages::UNEXPECTED_REPLY)),
            Err(e) => return Err(messages::get_steps_failed(&cause(e))),
        }
    } else {
        None
    };
    let step_outputs = if args.include_step_outputs {
        match client.request(Request::GetStepOutputs { task_id: args.task_id }).await {
            Ok(Reply::StepOutputs { outputs }) => Some(outputs),
            Ok(_) => return Err(messages::get_outputs_failed(proto::messages::UNEXPECTED_REPLY)),
            Err(e) => return Err(messages::get_outputs_failed(&cause(e))),
        }
    } else {
        None
    };
    let step_passes = if args.include_step_passes {
        match client.request(Request::GetStepPasses { task_id: args.task_id }).await {
            Ok(Reply::StepPasses { passes }) => Some(passes),
            Ok(_) => return Err(messages::get_passes_failed(proto::messages::UNEXPECTED_REPLY)),
            Err(e) => return Err(messages::get_passes_failed(&cause(e))),
        }
    } else {
        None
    };
    // Output is best-effort: a failure leaves the section out. The live agent buffer answers first,
    // then the task log.
    let output = if args.tail_output > 0 {
        let request = Request::GetOutput {
            agent_id: args.task_id.to_string(),
            from_line: 0,
        };
        match client.request(request).await {
            Ok(Reply::OutputChunk {
                lines,
                total_lines,
                live,
                ..
            }) => {
                let keep = usize::try_from(args.tail_output).unwrap_or(usize::MAX);
                let lines = lines.iter().skip(lines.len().saturating_sub(keep)).cloned().collect();
                Some(TaskOutput {
                    source: if live { "agent_buffer" } else { "task_log" },
                    lines,
                    total_lines,
                })
            }
            _ => None,
        }
    } else {
        None
    };
    json_result(&GetTaskResult {
        task,
        steps,
        step_outputs,
        step_passes,
        output,
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListTasksArgs {
    all_projects: bool,
    project_path: String,
    status: String,
    track: String,
    limit: Option<i64>,
}

/// One compact task in a listing; field order is held output.
#[derive(Serialize)]
struct TaskSummary {
    id: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_path: String,
    title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    slug: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    track: String,
    status: String,
    effective_status: String,
    priority: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    workflow: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    current_step: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    branch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    error_message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    blocked_by: Vec<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    waits_on: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    follow_up_of: Option<i64>,
    #[serde(with = "proto::task::time")]
    created_at: Timestamp,
    #[serde(with = "proto::task::opt_time", skip_serializing_if = "Option::is_none")]
    completed_at: Option<Timestamp>,
    #[serde(with = "proto::task::opt_time", skip_serializing_if = "Option::is_none")]
    hibernated_at: Option<Timestamp>,
    #[serde(with = "proto::task::opt_time", skip_serializing_if = "Option::is_none")]
    not_before: Option<Timestamp>,
}

impl From<TaskInfo> for TaskSummary {
    fn from(t: TaskInfo) -> TaskSummary {
        TaskSummary {
            id: t.id,
            project_name: t.project_name,
            project_path: t.project_path,
            title: t.title,
            slug: t.slug,
            track: t.track,
            status: t.status,
            effective_status: t.effective_status,
            priority: t.priority,
            workflow: t.workflow,
            current_step: t.current_step,
            branch: t.branch,
            error_message: t.error_message,
            blocked_by: t.blocked_by,
            waits_on: t.waits_on,
            follow_up_of: t.follow_up_of,
            created_at: t.created_at,
            completed_at: t.completed_at,
            hibernated_at: t.hibernated_at,
            not_before: t.not_before,
        }
    }
}

/// `list_tasks`' result.
#[derive(Serialize)]
struct ListTasksResult {
    #[serde(skip_serializing_if = "String::is_empty")]
    project_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    project_path: String,
    count: usize,
    total_matched: usize,
    tasks: Vec<TaskSummary>,
}

/// The default listing size.
const DEFAULT_LIMIT: i64 = 50;

/// Whether a task is on the track `reference` (lowercased): by slug or
/// numeric ID.
fn on_track(t: &TaskInfo, reference: &str) -> bool {
    if !t.track.is_empty() && t.track.to_lowercase() == reference {
        return true;
    }
    matches!((t.track_id, reference.parse::<i64>()), (Some(id), Ok(want)) if id == want)
}

/// `list_tasks`.
pub async fn list_tasks(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: ListTasksArgs = bind(args)?;
    let mut result = ListTasksResult {
        project_name: String::new(),
        project_path: String::new(),
        count: 0,
        total_matched: 0,
        tasks: Vec::new(),
    };
    let tasks = if args.all_projects {
        let req = Request::ListTasks { project_id: 0, project_name: String::new() };
        list_request(client, req).await.map_err(|e| messages::list_failed(&e))?
    } else {
        let root = resolve_project_path(args.project_path).await?;
        let name = domain::task::project_name_from_path(&root);
        let req = Request::ListTasks { project_id: 0, project_name: name.clone() };
        let by_name = list_request(client, req).await.map_err(|e| messages::list_failed(&e))?;
        let root_text = root.to_string_lossy().into_owned();
        // Narrow to the exact path unless that drops every task.
        let exact: Vec<TaskInfo> = by_name.iter().filter(|t| t.project_path == root_text).cloned().collect();
        result.project_name = name;
        result.project_path = root_text;
        if exact.is_empty() { by_name } else { exact }
    };
    let limit = match args.limit {
        Some(n) if n < 0 => return Err(messages::NEGATIVE_LIMIT.to_owned()),
        Some(n) => n,
        None => DEFAULT_LIMIT,
    };
    let track = args.track.trim().to_lowercase();
    let mut matched: Vec<TaskInfo> = tasks
        .into_iter()
        .filter(|t| args.status.is_empty() || t.status == args.status || t.effective_status == args.status)
        .filter(|t| track.is_empty() || on_track(t, &track))
        .collect();
    matched.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
    result.total_matched = matched.len();
    if let Ok(limit) = usize::try_from(limit)
        && limit > 0
    {
        matched.truncate(limit);
    }
    result.tasks = matched.into_iter().map(TaskSummary::from).collect();
    result.count = result.tasks.len();
    json_result(&result)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UpdateTaskArgs {
    task_id: i64,
    workflow_yaml: String,
    input: String,
    title: String,
    priority: String,
    track: String,
    not_before: String,
    clear_not_before: bool,
    step_context: BTreeMap<String, String>,
    add_blocked_by: Vec<i64>,
    remove_blocked_by: Vec<i64>,
}

/// `update_task`. Every check runs before the first change; changes then apply one at a time.
pub async fn update_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let a: UpdateTaskArgs = bind(args)?;
    if a.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    if a.workflow_yaml.is_empty()
        && a.input.is_empty()
        && a.title.is_empty()
        && a.priority.is_empty()
        && a.track.is_empty()
        && a.not_before.is_empty()
        && !a.clear_not_before
        && a.step_context.is_empty()
        && a.add_blocked_by.is_empty()
        && a.remove_blocked_by.is_empty()
    {
        return Err(messages::NOTHING_TO_UPDATE.to_owned());
    }
    if !a.not_before.is_empty() && a.clear_not_before {
        return Err(messages::NOT_BEFORE_EXCLUSIVE.to_owned());
    }
    let not_before = match a.not_before.as_str() {
        "" => None,
        raw => Some(parse_not_before(raw)?),
    };
    for (field, value) in [("workflow_yaml", &a.workflow_yaml), ("input", &a.input), ("title", &a.title)] {
        if !value.is_empty() && value.trim().is_empty() {
            return Err(messages::must_not_be_empty(field));
        }
    }
    if !a.priority.is_empty() && domain::task::Priority::parse(&a.priority).is_none() {
        return Err(messages::invalid_priority(&a.priority));
    }
    if !a.track.is_empty() && a.track.trim().is_empty() {
        return Err(messages::must_not_be_empty("track"));
    }
    for &id in a.add_blocked_by.iter().chain(&a.remove_blocked_by) {
        if id <= 0 {
            return Err(messages::dependency_not_positive(id));
        }
        if id == a.task_id {
            return Err(messages::self_dependency(a.task_id));
        }
    }

    let id = a.task_id;
    let mut updated: Option<TaskInfo> = None;
    let mut warnings: Vec<WorkflowWarning> = Vec::new();
    if !a.workflow_yaml.is_empty() {
        // Applied first, so a rejected definition changes nothing.
        let req = Request::UpdateTaskWorkflow { task_id: id, workflow_yaml: a.workflow_yaml };
        let (task, found) = warned_task_request(client, req)
            .await
            .map_err(|e| messages::update_failed("workflow_yaml", &e, false))?;
        updated = Some(task);
        warnings = found;
    }
    let field = |field: &'static str, value: String| Request::UpdateField { task_id: id, field: field.to_owned(), value };
    let mut steps: Vec<(&'static str, Request)> = Vec::new();
    if !a.input.is_empty() {
        steps.push(("input", field("input", a.input)));
    }
    if !a.title.is_empty() {
        steps.push(("title", field("title", a.title)));
    }
    if !a.priority.is_empty() {
        steps.push(("priority", Request::UpdatePriority { task_id: id, priority: a.priority }));
    }
    if !a.track.is_empty() {
        steps.push(("track", field("track", a.track)));
    }
    if not_before.is_some() || a.clear_not_before {
        steps.push((
            "not_before",
            Request::UpdateNotBefore { task_id: id, not_before: not_before.map(|t| t.to_string()) },
        ));
    }
    if !a.step_context.is_empty() {
        steps.push((
            "step_context",
            Request::UpdateStepContext { task_id: id, entries: a.step_context },
        ));
    }
    for (name, req) in steps {
        let task = task_request(client, req)
            .await
            .map_err(|e| messages::update_failed(name, &e, updated.is_some()))?;
        updated = Some(task);
    }
    // Removals first, then additions, so an ID in both ends up a blocker.
    let edges = a
        .remove_blocked_by
        .iter()
        .map(|dep| (*dep, "remove"))
        .chain(a.add_blocked_by.iter().map(|dep| (*dep, "add")));
    for (dep, action) in edges {
        let req = Request::UpdateDependency {
            task_id: id,
            blocked_by: dep,
            action: action.to_owned(),
        };
        let task = task_request(client, req).await.map_err(|e| {
            if action == "add" {
                messages::add_dependency_failed(dep, &e, updated.is_some())
            } else {
                messages::remove_dependency_failed(dep, &e, updated.is_some())
            }
        })?;
        updated = Some(task);
    }
    match &updated {
        Some(task) => json_result(&WarnedTask { task, warnings }),
        None => json_result(&updated),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RetryTaskArgs {
    task_id: i64,
    step_name: String,
    resume: bool,
}

/// `retry_task`.
pub async fn retry_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: RetryTaskArgs = bind(args)?;
    if args.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    let req = Request::RetryTask {
        task_id: args.task_id,
        step_name: args.step_name.trim().to_owned(),
        resume: args.resume,
    };
    let task = task_request(client, req)
        .await
        .map_err(|e| messages::retry_failed(&e))?;
    json_result(&task)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RetryMergeArgs {
    task_id: i64,
}

/// `retry_merge`.
pub async fn retry_merge(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: RetryMergeArgs = bind(args)?;
    if args.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    let task = task_request(client, Request::RetryMerge { task_id: args.task_id })
        .await
        .map_err(|e| messages::retry_merge_failed(&e))?;
    json_result(&task)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct StopTaskArgs {
    task_id: i64,
}

/// `stop_task`.
pub async fn stop_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: StopTaskArgs = bind(args)?;
    if args.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    let task = task_request(client, Request::StopTask { task_id: args.task_id })
        .await
        .map_err(|e| messages::stop_failed(&e))?;
    json_result(&task)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AdvanceTaskArgs {
    task_id: i64,
}

/// `advance_task`: the daemon's outcome as plain text.
pub async fn advance_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: AdvanceTaskArgs = bind(args)?;
    if args.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    match client.request(Request::AdvanceTask { task_id: args.task_id }).await {
        Ok(Reply::Ok { message }) => Ok(message.unwrap_or_default()),
        Ok(_) => Err(messages::advance_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::advance_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ContinueTaskArgs {
    task_id: i64,
    workflow: String,
    prompt: String,
}

/// `continue_task`: always terminal-only, so an agent never passes an approval gate through it.
pub async fn continue_task(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: ContinueTaskArgs = bind(args)?;
    if args.task_id <= 0 {
        return Err(messages::TASK_ID_POSITIVE.to_owned());
    }
    let workflow = args.workflow.trim().to_owned();
    if workflow.is_empty() {
        return Err(messages::CONTINUE_WORKFLOW_REQUIRED.to_owned());
    }
    let req = Request::ContinueTask {
        task_id: args.task_id,
        workflow,
        prompt: args.prompt,
        terminal_only: true,
    };
    let task = task_request(client, req)
        .await
        .map_err(|e| messages::continue_failed(&e))?;
    json_result(&task)
}

/// `task_id` when positive, else `$SAKUSEN_TASK_ID`; a negative value is a caller mistake, never
/// defaulted.
fn task_id_from_env(explicit: i64, arg: &str) -> Result<i64, String> {
    if explicit > 0 {
        return Ok(explicit);
    }
    if explicit < 0 {
        return Err(format!("{arg} must be a positive integer"));
    }
    let value = std::env::var("SAKUSEN_TASK_ID").unwrap_or_default();
    if value.is_empty() {
        return Err(messages::task_id_required(arg));
    }
    match value.parse::<i64>() {
        Ok(id) if id > 0 => Ok(id),
        _ => Err(messages::invalid_env_task_id(&value)),
    }
}

/// `step_name` when non-blank, else `$SAKUSEN_STEP`.
fn step_name_from_env(explicit: &str) -> Result<String, String> {
    let name = explicit.trim();
    if !name.is_empty() {
        return Ok(name.to_owned());
    }
    let env = std::env::var("SAKUSEN_STEP").unwrap_or_default();
    match env.trim() {
        "" => Err(messages::STEP_NAME_REQUIRED.to_owned()),
        name => Ok(name.to_owned()),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UpdateStepOutputArgs {
    task_id: i64,
    step_name: String,
    output: String,
    mode: String,
}

/// `update_step_output`: the daemon checks the step is the task's active one.
pub async fn update_step_output(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: UpdateStepOutputArgs = bind(args)?;
    let task_id = task_id_from_env(args.task_id, "task_id")?;
    let step_name = step_name_from_env(&args.step_name)?;
    let mode = args.mode.trim().to_lowercase();
    let mode = if mode.is_empty() { "replace".to_owned() } else { mode };
    if mode != "replace" && mode != "append" {
        return Err(messages::invalid_mode(&args.mode));
    }
    let req = Request::UpdateActiveStepOutput {
        task_id,
        step_name,
        output: args.output,
        mode,
    };
    match client.request(req).await {
        Ok(Reply::Ok { .. }) => Ok("ok".to_owned()),
        Ok(_) => Err(messages::update_step_output_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::update_step_output_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FailStepArgs {
    task_id: i64,
    step_name: String,
    reason: String,
}

/// The `fail_step` request, checked before the daemon is contacted.
fn fail_step_request(args: FailStepArgs) -> Result<Request, String> {
    let task_id = task_id_from_env(args.task_id, "task_id")?;
    let step_name = step_name_from_env(&args.step_name)?;
    let reason = args.reason.trim();
    if reason.is_empty() {
        return Err(messages::REASON_REQUIRED.to_owned());
    }
    Ok(Request::FailStep { task_id, step_name, reason: reason.to_owned() })
}

/// `fail_step`: the daemon checks the step is the task's running headless step.
pub async fn fail_step(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let req = fail_step_request(bind(args)?)?;
    match client.request(req).await {
        Ok(Reply::Ok { message }) => Ok(message.unwrap_or_else(|| "ok".to_owned())),
        Ok(_) => Err(messages::fail_step_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::fail_step_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PublishItemsArgs {
    task_id: i64,
    step_name: String,
    items: Vec<proto::PublishedItem>,
}

/// The `publish_items` reply.
#[derive(Serialize)]
struct PublishItemsResult {
    count: i64,
    items: Vec<proto::PublishedItem>,
}

/// `publish_items`: the daemon validates the list.
pub async fn publish_items(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: PublishItemsArgs = bind(args)?;
    let task_id = task_id_from_env(args.task_id, "task_id")?;
    let step_name = step_name_from_env(&args.step_name)?;
    let req = Request::PublishItems { task_id, step_name, items: args.items };
    match client.request(req).await {
        Ok(Reply::PublishedItems { count, items }) => json_result(&PublishItemsResult { count, items }),
        Ok(_) => Err(messages::publish_items_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::publish_items_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CreateTrackArgs {
    name: String,
    parent_track: String,
    scope: String,
    workflow: String,
    description: String,
    context: String,
    project_path: String,
}

/// `create_track`.
pub async fn create_track(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: CreateTrackArgs = bind(args)?;
    if args.name.trim().is_empty() {
        return Err(messages::TRACK_NAME_REQUIRED.to_owned());
    }
    let scope = args.scope.trim().to_lowercase();
    if !matches!(scope.as_str(), "" | "project" | "global") {
        return Err(messages::invalid_scope(&args.scope));
    }
    let global = scope == "global";
    // A global track needs no project; a failed lookup is ignored there.
    let project_path = match resolve_project_path(args.project_path).await {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) if global => String::new(),
        Err(e) => return Err(e),
    };
    let req = proto::CreateTrackRequest {
        name: args.name,
        parent_track: args.parent_track,
        global,
        workflow: args.workflow,
        context: args.context,
        description: args.description,
        project_path,
    };
    match client.request(Request::CreateTrack(Box::new(req))).await {
        Ok(Reply::Track { track }) => json_result(&track),
        Ok(_) => Err(messages::create_track_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::create_track_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GetTrackArgs {
    track: String,
    project_path: String,
}

/// `get_track`.
pub async fn get_track(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: GetTrackArgs = bind(args)?;
    let track = args.track.trim();
    if track.is_empty() {
        return Err(messages::TRACK_REF_REQUIRED.to_owned());
    }
    let project_path = resolve_project_path(args.project_path).await?.to_string_lossy().into_owned();
    let req = Request::GetTrack { project_path, track: track.to_owned() };
    match client.request(req).await {
        Ok(Reply::TrackDetail(detail)) => json_result(&detail),
        Ok(_) => Err(messages::get_track_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::get_track_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListTracksArgs {
    project_path: String,
}

/// `list_tracks`.
pub async fn list_tracks(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: ListTracksArgs = bind(args)?;
    let project_path = resolve_project_path(args.project_path).await?.to_string_lossy().into_owned();
    match client.request(Request::ListTracks { project_path }).await {
        Ok(Reply::TrackList { tracks }) => json_result(&tracks),
        Ok(_) => Err(messages::list_tracks_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::list_tracks_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UpdateTrackArgs {
    task_id: i64,
    context: String,
    context_mode: String,
    description: String,
}

/// `update_track`: the calling task's own track only.
pub async fn update_track(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: UpdateTrackArgs = bind(args)?;
    let task_id = task_id_from_env(args.task_id, "task_id")?;
    if args.context.is_empty() && args.description.is_empty() {
        return Err(messages::TRACK_UPDATE_EMPTY.to_owned());
    }
    if !args.description.is_empty() && args.description.trim().is_empty() {
        return Err(messages::TRACK_DESCRIPTION_EMPTY.to_owned());
    }
    let mode = args.context_mode.trim().to_lowercase();
    let mode = if mode.is_empty() { "append".to_owned() } else { mode };
    if mode != "replace" && mode != "append" {
        return Err(messages::invalid_context_mode(&args.context_mode));
    }
    let mut applied = Vec::new();
    if !args.context.is_empty() {
        let req = Request::UpdateTaskTrackContext { task_id, context: args.context, mode: mode.clone() };
        match client.request(req).await {
            Ok(Reply::Ok { .. }) => applied.push(format!("context ({mode})")),
            Ok(_) => return Err(messages::update_track_context_failed(proto::messages::UNEXPECTED_REPLY)),
            Err(e) => return Err(messages::update_track_context_failed(&cause(e))),
        }
    }
    if !args.description.is_empty() {
        let suffix = if applied.is_empty() { "" } else { messages::CONTEXT_ALREADY_APPLIED };
        let req = Request::UpdateTaskTrackDescription { task_id, description: args.description };
        match client.request(req).await {
            Ok(Reply::Ok { .. }) => applied.push("description".to_owned()),
            Ok(_) => {
                return Err(messages::update_track_description_failed(proto::messages::UNEXPECTED_REPLY, suffix));
            }
            Err(e) => return Err(messages::update_track_description_failed(&cause(e), suffix)),
        }
    }
    Ok(format!("ok: updated {} on task #{task_id}'s track", applied.join(" and ")))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WaitForTaskStatusArgs {
    task_ids: Vec<i64>,
    statuses: Vec<String>,
    timeout_seconds: Option<i64>,
}

/// `wait_for_task_status`. Every argument is checked before the call opens its own daemon
/// connection.
pub async fn wait_for_task_status(socket: &std::path::Path, args: Option<Map<String, Value>>) -> Outcome {
    let a: WaitForTaskStatusArgs = bind(args)?;
    if a.task_ids.is_empty() {
        return Err(messages::TASK_IDS_REQUIRED.to_owned());
    }
    if let Some(&bad) = a.task_ids.iter().find(|&&id| id <= 0) {
        return Err(messages::task_ids_not_positive(bad));
    }
    let statuses = client::wait::parse_statuses(&a.statuses)?;
    let timeout = match a.timeout_seconds {
        None => WAIT_DEFAULT_TIMEOUT,
        Some(s) if (1..=3600).contains(&s) => s,
        Some(_) => return Err(messages::WAIT_TIMEOUT_RANGE.to_owned()),
    };
    let client = Client::connect(socket)
        .await
        .map_err(|e| messages::daemon_unreachable(&e.to_string()))?;
    let secs = u64::try_from(timeout).unwrap_or(1);
    let result = client::wait::wait_for_status(&client, &a.task_ids, &statuses, Some(Duration::from_secs(secs)))
        .await
        .map_err(|e| messages::wait_failed(&e.to_string()))?;
    json_result(&result)
}

/// `wait_for_task_status`'s default timeout in seconds.
const WAIT_DEFAULT_TIMEOUT: i64 = 600;

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListRoutinesArgs {
    project_path: String,
}

/// One routine as agents see it, addressed by name; field order is held output.
#[derive(Serialize)]
struct RoutineSummary {
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    description: String,
    workflow: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    cadence: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    after: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    input: String,
    requires_input: bool,
    paused: bool,
    #[serde(with = "proto::task::opt_time", skip_serializing_if = "Option::is_none")]
    next_fire_at: Option<Timestamp>,
    #[serde(with = "proto::task::opt_time", skip_serializing_if = "Option::is_none")]
    last_fired_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_task_id: Option<i64>,
}

#[derive(Serialize)]
struct RoutineList {
    routines: Vec<RoutineSummary>,
}

/// `list_routines`.
pub async fn list_routines(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: ListRoutinesArgs = bind(args)?;
    let project_path = resolve_project_path(args.project_path).await?.to_string_lossy().into_owned();
    let periodics = match client.request(Request::ListPeriodics { project_id: 0, project_path }).await {
        Ok(Reply::Periodics { periodics }) => periodics,
        Ok(_) => return Err(messages::list_routines_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => return Err(messages::list_routines_failed(&cause(e))),
    };
    let routines = periodics
        .into_iter()
        .map(|r| RoutineSummary {
            name: r.name,
            description: r.description,
            workflow: r.workflow,
            next_fire_at: if r.cadence.is_empty() { None } else { r.next_fire_at },
            cadence: r.cadence,
            after: r.after,
            input: r.input,
            requires_input: r.requires_input,
            paused: r.paused,
            last_fired_at: r.last_fired_at,
            last_task_id: r.last_task_id,
        })
        .collect();
    json_result(&RoutineList { routines })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RunRoutineArgs {
    name: String,
    project_path: String,
    input: String,
}

/// `run_routine`.
pub async fn run_routine(client: &Client, args: Option<Map<String, Value>>) -> Outcome {
    let args: RunRoutineArgs = bind(args)?;
    if args.name.is_empty() {
        return Err(messages::ROUTINE_NAME_REQUIRED.to_owned());
    }
    let project_path = resolve_project_path(args.project_path).await?.to_string_lossy().into_owned();
    let req = Request::FirePeriodicNow { project_path, name: args.name, input: args.input };
    match client.request(req).await {
        Ok(Reply::Task { task }) => json_result(&task),
        Ok(_) => Err(messages::run_routine_failed(proto::messages::UNEXPECTED_REPLY)),
        Err(e) => Err(messages::run_routine_failed(&cause(e))),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ValidateWorkflowArgs {
    workflow_yaml: String,
    project_path: String,
}

/// The `validate_workflow` result.
#[derive(Serialize)]
struct ValidateWorkflowResult {
    valid: bool,
    errors: Vec<config::submitted::Issue>,
    warnings: Vec<config::submitted::Warning>,
}

/// `validate_workflow`: checks a definition against the project's merged configuration without
/// contacting the daemon.
pub async fn validate_workflow(env: &domain::instance::Env, args: Option<Map<String, Value>>) -> Outcome {
    let args: ValidateWorkflowArgs = bind(args)?;
    if args.workflow_yaml.trim().is_empty() {
        return Err(messages::WORKFLOW_YAML_REQUIRED.to_owned());
    }
    let project_path = resolve_project_path(args.project_path).await?;
    let env = env.clone();
    let yaml = args.workflow_yaml;
    let checked = tokio::task::spawn_blocking(move || {
        let cfg = config::load(&env, &project_path).map_err(|e| messages::load_config_failed(&project_path, &e.to_string()))?;
        Ok::<_, String>(config::submitted::check_submitted(&cfg, &yaml, "dynamic"))
    })
    .await
    .map_err(|e| e.to_string())??;
    json_result(&ValidateWorkflowResult {
        valid: checked.errors.is_empty(),
        errors: checked.errors,
        warnings: checked.warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(task_id: i64, step_name: &str, reason: &str) -> FailStepArgs {
        FailStepArgs { task_id, step_name: step_name.into(), reason: reason.into() }
    }

    #[test]
    fn fail_step_checks_its_arguments_before_the_daemon() {
        assert_eq!(fail_step_request(args(3, "a", " \n")), Err("reason is required".to_owned()));
        assert_eq!(fail_step_request(args(-1, "a", "x")), Err("task_id must be a positive integer".to_owned()));
        assert_eq!(
            fail_step_request(args(3, " a ", " red CI ")),
            Ok(Request::FailStep { task_id: 3, step_name: "a".into(), reason: "red CI".into() })
        );
    }
}
