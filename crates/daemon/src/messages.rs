//! Held daemon text: every user-visible daemon string lives here.

use domain::text::quote;
use std::path::Path;

/// Startup line.
pub fn started(socket: &Path, pid: u32, ppid: u32) -> String {
    format!(
        "Daemon started, listening on {} (pid={pid}, ppid={ppid})",
        socket.display()
    )
}

/// Last line of a clean shutdown.
pub const STOPPED: &str = "Daemon stopped";

/// A stale socket removed by the single-instance guard.
pub fn removed_stale_socket(socket: &Path) -> String {
    format!("Removed stale daemon socket {}", socket.display())
}

/// A file the shutdown could not remove.
pub fn remove_warning(path: &Path, cause: &str) -> String {
    format!("Warning: failed to remove {}: {cause}", path.display())
}

/// A signal that started the shutdown. `name` is the lower-case
/// signal name (`interrupt`, `terminated`), double-quoted.
pub fn received_signal(name: &str, pid: u32, ppid: u32) -> String {
    format!(
        "Received signal {} (pid={pid}, ppid={ppid})",
        domain::text::quote(name)
    )
}

/// A create with no project.
pub const PROJECT_PATH_REQUIRED: &str = "project_path is required";

/// A create with no input, checkout or tmux first step.
pub const INPUT_EMPTY: &str = "input cannot be empty";

/// Both branch modes at once.
pub const CHECKOUT_AND_BRANCH: &str = "cannot specify both --checkout and --branch";

/// The project row could not be found or created.
pub fn failed_to_resolve_project(cause: &str) -> String {
    format!("failed to resolve project: {cause}")
}

/// A blank track reference.
pub const TRACK_REF_REQUIRED: &str = "track reference is required";

/// A blank track name.
pub const TRACK_NAME_REQUIRED: &str = "track name is required";

/// A track name with no slug characters.
pub const TRACK_EMPTY_SLUG: &str = "track name produces an empty slug";

/// `fail_step` with a blank reason.
pub const REASON_REQUIRED: &str = "reason is required";

/// `fail_step` on a task that is not running a step.
pub fn fail_step_no_running_step(task: i64) -> String {
    format!("task #{task} has no running step")
}

/// A step-addressed request with no step.
pub const STEP_NAME_REQUIRED: &str = "step_name is required";

/// A step-addressed request naming a step that is not the active one.
pub fn step_not_active(step: &str, current: &str) -> String {
    format!("step {} is not the active step (current: {})", quote(step), quote(current))
}

/// `fail_step` naming a parallel group.
pub fn fail_step_group(group: &str) -> String {
    format!("{} is a parallel group; fail the branch instead", quote(group))
}

/// `fail_step` naming a fanout or reference step.
pub fn fail_step_not_agent(step: &str) -> String {
    format!("step {} is not an agent step", quote(step))
}

/// `fail_step` naming a tmux step.
pub fn fail_step_tmux(step: &str) -> String {
    format!("step {} runs in tmux; fail_step is only for headless steps", quote(step))
}

/// `fail_step` whose step has no running record.
pub fn fail_step_no_row(step: &str, task: i64) -> String {
    format!("step {} has no running row for task #{task}", quote(step))
}

/// `fail_step` whose reason could not be stored.
pub fn fail_step_record_failed(cause: &str) -> String {
    format!("failed to record step failure: {cause}")
}

/// `fail_step` accepted.
pub fn fail_step_recorded(step: &str, reason: &str) -> String {
    format!("step {} will fail when its agent's turn ends: {reason}", quote(step))
}

/// A task-addressed request with no task.
pub const TASK_ID_REQUIRED: &str = "task_id is required";

/// A project track created without a project.
pub const TRACK_PROJECT_PATH_REQUIRED: &str = "project_path is required for project tracks";

/// A track reference that matches no track.
pub fn track_not_found(reference: &str) -> String {
    match reference.parse::<i64>() {
        Ok(id) => format!("track #{id} not found"),
        Err(_) => format!("track {} not found", domain::text::quote(reference)),
    }
}

/// A named workflow the project does not define.
pub fn unknown_workflow(name: &str, project_path: &str) -> String {
    format!(
        "unknown workflow {} for project {project_path} (check the `workflows:` list in .sakusen.yml)",
        domain::text::quote(name)
    )
}

/// A `not_before` that is not RFC3339.
pub fn invalid_not_before(value: &str) -> String {
    format!(
        "invalid not-before time {}: expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00",
        domain::text::quote(value)
    )
}

/// An explicit blocker in a status that would strand the task.
pub fn blocker_is(id: i64, status: &str) -> String {
    format!("task #{id} in blocked_by is {status}")
}

/// A `follow_up_of` ID that names no task.
pub fn follow_up_missing(id: i64) -> String {
    format!("task #{id} in follow_up_of does not exist")
}

/// A `follow_up_of` origin in another project.
pub fn follow_up_other_project(id: i64) -> String {
    format!("task #{id} in follow_up_of belongs to another project")
}

/// An explicit blocker ID that names no task.
pub fn blocker_missing(id: i64) -> String {
    format!("task #{id} in blocked_by does not exist")
}

/// The insert failed.
pub fn failed_to_create_task(cause: &str) -> String {
    format!("failed to create task: {cause}")
}

/// `get_task` failed.
pub fn failed_to_get_task(cause: &str) -> String {
    format!("failed to get task: {cause}")
}

/// A failed read of task `task`.
pub fn failed_to_get_task_id(task: i64, cause: &str) -> String {
    format!("failed to get task #{task}: {cause}")
}

/// `list_tasks` failed.
pub fn failed_to_get_tasks(cause: &str) -> String {
    format!("failed to get tasks: {cause}")
}

/// `workflow` and `workflow_yaml` together.
pub const WORKFLOW_AND_YAML: &str = "workflow and workflow_yaml are mutually exclusive";

/// `workflow_yaml` with `tmux_direct`.
pub const YAML_AND_TMUX_DIRECT: &str = "workflow_yaml and tmux_direct are mutually exclusive";

/// `workflow_overlay` with `workflow_yaml`.
pub const OVERLAY_AND_YAML: &str = "workflow_overlay and workflow_yaml are mutually exclusive";

/// `workflow_overlay` with `tmux_direct`.
pub const OVERLAY_AND_TMUX_DIRECT: &str = "workflow_overlay and tmux_direct are mutually exclusive";

/// `workflow_overlay` when no named workflow resolves.
pub const OVERLAY_NO_WORKFLOW: &str = "workflow_overlay needs a named workflow to apply to";

/// A `workflow_yaml` the daemon cannot check.
pub fn cannot_validate_workflow_yaml(cause: &str) -> String {
    format!("cannot validate workflow_yaml: {cause}")
}

/// `update_priority` with a value outside the four priorities.
pub fn invalid_priority(value: &str) -> String {
    format!("invalid priority: {value}")
}

/// `update_field` naming a field it cannot set.
pub fn unknown_field(field: &str) -> String {
    format!("unknown field: {field}")
}

/// A field update the store refused.
pub fn failed_to_update(field: &str, cause: &str) -> String {
    format!("failed to update {field}: {cause}")
}

/// A not-before change on a task that is not pending;
/// `status` is `not found` for an unknown task.
pub fn not_before_not_pending(task_id: i64, status: &str) -> String {
    format!("not_before can only be changed on a pending task (task #{task_id} is {status})")
}

/// The task could not be re-read after an update.
pub fn failed_to_load_after(what: &str, cause: &str) -> String {
    format!("failed to load task after {what}: {cause}")
}

/// The reason a `pending` task waits on `merge-failed` blockers, given in
/// ascending order; `""` without any.
pub fn stranded_reason(ids: &[i64]) -> String {
    match ids {
        [] => String::new(),
        [id] => format!("blocker task #{id} is merge-failed: retry its merge or remove the dependency"),
        _ => {
            let list: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
            format!(
                "blocker tasks {} are merge-failed: retry their merges or remove the dependencies",
                list.join(", ")
            )
        }
    }
}

/// A `step_context` naming no step or parallel branch of the task's
/// workflow.
pub fn step_context_unknown_step(task_id: i64, step: &str) -> String {
    format!("task #{task_id}'s workflow has no step or parallel branch {}", domain::text::quote(step))
}

/// A `step_context` naming a parallel group.
pub fn step_context_group(step: &str) -> String {
    format!(
        "step {} is a parallel group and has no prompt of its own; name one of its branches",
        domain::text::quote(step)
    )
}

/// A `step_context` naming a fanout step.
pub fn step_context_fanout(step: &str) -> String {
    format!("step {} is a fanout step and has no prompt of its own", domain::text::quote(step))
}

/// A `step_context` naming the task's active step.
pub fn step_context_active(task_id: i64, step: &str) -> String {
    format!(
        "step {} is task #{task_id}'s active step; its agent already has its prompt",
        domain::text::quote(step)
    )
}

/// A `step_context` naming a branch of the task's active group.
pub fn step_context_active_branch(task_id: i64, branch: &str, group: &str) -> String {
    format!(
        "step {} is a branch of task #{task_id}'s active step {}; its agent already has its prompt",
        domain::text::quote(branch),
        domain::text::quote(group)
    )
}

/// A whitespace-only `step_context` text.
pub fn step_context_blank(step: &str) -> String {
    format!(
        "step_context for step {} must not be blank; pass an empty string to clear it",
        domain::text::quote(step)
    )
}

/// A `step_context` on a task whose workflow cannot be loaded.
pub fn step_context_no_workflow(task_id: i64) -> String {
    format!("task #{task_id}'s workflow cannot be loaded, so step_context cannot be checked")
}

/// A `step_context` naming no step.
pub const STEP_CONTEXT_EMPTY: &str = "step_context must name at least one step";

/// A diff request naming a commit that is not one of the task's.
pub fn invalid_commit(commit: &str) -> String {
    format!("invalid commit {}: not one of the task's commits", quote(commit))
}

/// A diff or commit request for a task with no branch apart from its target.
pub const NOTHING_TO_COMPARE: &str = "nothing to compare: the task has no branch apart from its target";

/// A git query behind the diff view failed.
pub fn diff_failed(cause: &str) -> String {
    format!("diff failed: {cause}")
}
