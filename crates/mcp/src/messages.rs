//! Held MCP text: every user-visible string the MCP bridge emits lives
//! here.

use domain::text::quote;
use std::path::Path;

/// The server identity.
pub const SERVER_NAME: &str = "sakusen";
/// The server version.
pub const SERVER_VERSION: &str = "0.1.0";

/// The daemon could not be reached at startup.
pub fn daemon_not_reachable(socket: &Path, cause: &str) -> String {
    format!("sakusen daemon not reachable on {}: {cause}", socket.display())
}

/// A result that would not serialize.
pub fn failed_to_serialize(cause: &str) -> String {
    format!("failed to serialize result: {cause}")
}

/// Arguments of the wrong JSON type.
pub fn failed_to_bind(cause: &str) -> String {
    format!("failed to bind arguments: {cause}")
}

/// A call naming no advertised tool.
pub fn unknown_tool(name: &str) -> String {
    format!("tool {} not found", quote(name))
}

pub const TASK_ID_POSITIVE: &str = "task_id must be a positive integer";

pub fn invalid_project_path(cause: &str) -> String {
    format!("invalid project_path: {cause}")
}

pub fn no_current_dir(cause: &str) -> String {
    format!("failed to determine current directory: {cause}")
}

pub fn resolve_root_failed(cwd: &Path, cause: &str) -> String {
    format!(
        "failed to resolve project root from cwd {}: {cause}",
        quote(&cwd.to_string_lossy())
    )
}

pub fn no_project(cwd: &Path) -> String {
    format!(
        "project_path not provided and cwd {} is neither inside a git repository nor a directory containing .sakusen.yml",
        quote(&cwd.to_string_lossy())
    )
}

pub const WORKFLOW_REQUIRED: &str = "workflow or workflow_yaml is required — call list_workflows to see available workflows (only tmux_direct tasks may omit both)";

pub fn invalid_not_before(value: &str) -> String {
    format!(
        "invalid not-before time {}: expected RFC3339, e.g. 2026-01-02T15:04:05Z or 2026-01-02T15:04:05+02:00",
        quote(value)
    )
}

pub fn create_failed(cause: &str) -> String {
    format!("create task failed: {cause}")
}

pub fn get_failed(cause: &str) -> String {
    format!("get task failed: {cause}")
}

pub fn get_steps_failed(cause: &str) -> String {
    format!("get task steps failed: {cause}")
}

pub fn get_outputs_failed(cause: &str) -> String {
    format!("get step outputs failed: {cause}")
}

pub fn get_passes_failed(cause: &str) -> String {
    format!("get step passes failed: {cause}")
}

pub fn list_workflows_failed(cause: &str) -> String {
    format!("list workflows failed: {cause}")
}

pub fn list_failed(cause: &str) -> String {
    format!("list tasks failed: {cause}")
}

pub const NEGATIVE_LIMIT: &str = "limit must not be negative (pass 0 for no limit)";

pub const NOTHING_TO_UPDATE: &str = "at least one of workflow_yaml, input, title, priority, track, not_before, clear_not_before, step_context, add_blocked_by or remove_blocked_by must be supplied";

pub const NOT_BEFORE_EXCLUSIVE: &str = "not_before and clear_not_before are mutually exclusive";

/// A supplied but blank value.
pub fn must_not_be_empty(field: &str) -> String {
    format!("{field} must not be empty")
}

pub fn invalid_priority(value: &str) -> String {
    format!("invalid priority {}: must be low, medium, high, or urgent", quote(value))
}

pub fn dependency_not_positive(id: i64) -> String {
    format!("dependency task IDs must be positive integers, got {id}")
}

pub fn self_dependency(id: i64) -> String {
    format!("task #{id} cannot depend on itself")
}

/// `field` is `workflow_yaml`, `input`, `title`, `priority`, `track`,
/// `not_before` or `step_context`.
pub fn update_failed(field: &str, cause: &str, applied: bool) -> String {
    format!("failed to update {field}: {cause}{}", applied_suffix(applied))
}

pub fn remove_dependency_failed(id: i64, cause: &str, applied: bool) -> String {
    format!("failed to remove dependency on task #{id}: {cause}{}", applied_suffix(applied))
}

pub fn add_dependency_failed(id: i64, cause: &str, applied: bool) -> String {
    format!("failed to add dependency on task #{id}: {cause}{}", applied_suffix(applied))
}

fn applied_suffix(applied: bool) -> &'static str {
    if applied {
        " (earlier changes in this call were already applied)"
    } else {
        ""
    }
}

/// Parts of a tool this build does not serve yet; the cause inside a held
/// prefix.
pub const NOT_PORTED: &str = "not supported by this build yet";

/// A failed `retry_task`.
pub fn retry_failed(cause: &str) -> String {
    format!("retry task failed: {cause}")
}

/// A failed `retry_merge`.
pub fn retry_merge_failed(cause: &str) -> String {
    format!("retry merge failed: {cause}")
}

/// A failed `stop_task`.
pub fn stop_failed(cause: &str) -> String {
    format!("stop task failed: {cause}")
}

/// A blank `create_track` name.
pub const TRACK_NAME_REQUIRED: &str = "name is required";

/// A `create_track` scope other than `project` or `global`.
pub fn invalid_scope(scope: &str) -> String {
    format!("invalid scope {}: must be \"project\" or \"global\"", domain::text::quote(scope))
}

/// A failed `create_track`.
pub fn create_track_failed(cause: &str) -> String {
    format!("create track failed: {cause}")
}

/// A blank `get_track` reference.
pub const TRACK_REF_REQUIRED: &str = "track is required (slug or numeric ID)";

/// A failed `get_track`.
pub fn get_track_failed(cause: &str) -> String {
    format!("get track failed: {cause}")
}

/// A failed `list_tracks`.
pub fn list_routines_failed(cause: &str) -> String {
    format!("list routines failed: {cause}")
}

pub fn run_routine_failed(cause: &str) -> String {
    format!("run routine failed: {cause}")
}

/// A `run_routine` with no name.
pub const ROUTINE_NAME_REQUIRED: &str = "name is required";

pub fn list_tracks_failed(cause: &str) -> String {
    format!("list tracks failed: {cause}")
}

/// An `update_track` with neither field.
pub const TRACK_UPDATE_EMPTY: &str = "at least one of context or description must be supplied";

/// A whitespace-only `update_track` description.
pub const TRACK_DESCRIPTION_EMPTY: &str = "description must not be empty";

/// An `update_track` context mode other than replace or append.
pub fn invalid_context_mode(mode: &str) -> String {
    format!(
        "invalid context_mode {}: must be \"replace\" or \"append\"",
        domain::text::quote(mode)
    )
}

/// A failed `update_track` context write.
pub fn update_track_context_failed(cause: &str) -> String {
    format!("update track context failed: {cause}")
}

/// Appended to a failed description write after a context write.
pub const CONTEXT_ALREADY_APPLIED: &str = " (the context update in this call was already applied)";

/// A failed `update_track` description write.
pub fn update_track_description_failed(cause: &str, suffix: &str) -> String {
    format!("update track description failed: {cause}{suffix}")
}

/// A failed `advance_task`.
pub fn advance_failed(cause: &str) -> String {
    format!("advance task failed: {cause}")
}

/// A failed `continue_task`.
pub fn continue_failed(cause: &str) -> String {
    format!("continue task failed: {cause}")
}

/// `continue_task` with a blank workflow.
pub const CONTINUE_WORKFLOW_REQUIRED: &str = "workflow is required — call list_workflows to see available workflows";

/// A missing `task_id` with no `SAKUSEN_TASK_ID`.
pub fn task_id_required(arg: &str) -> String {
    format!("{arg} is required (SAKUSEN_TASK_ID env var not set; this tool must be called from a running sakusen step)")
}

/// An unusable `SAKUSEN_TASK_ID`.
pub fn invalid_env_task_id(value: &str) -> String {
    format!("invalid SAKUSEN_TASK_ID={}", domain::text::quote(value))
}

/// A missing `step_name` with no `SAKUSEN_STEP`.
pub const STEP_NAME_REQUIRED: &str =
    "step_name is required (SAKUSEN_STEP env var not set; this tool must be called from a running sakusen step)";

/// An unknown publish mode.
pub fn invalid_mode(mode: &str) -> String {
    format!("invalid mode {}: must be \"replace\" or \"append\"", domain::text::quote(mode))
}

/// A failed `update_step_output`.
pub fn update_step_output_failed(cause: &str) -> String {
    format!("update step output failed: {cause}")
}

/// `fail_step` with a blank reason.
pub const REASON_REQUIRED: &str = "reason is required";

/// A failed `fail_step`.
pub fn fail_step_failed(cause: &str) -> String {
    format!("fail step failed: {cause}")
}

/// A daemon failure of `publish_items`.
pub fn publish_items_failed(cause: &str) -> String {
    format!("publish items failed: {cause}")
}

/// `wait_for_task_status` without IDs.
pub const TASK_IDS_REQUIRED: &str = "task_ids is required and must be non-empty";

/// A non-positive watched ID.
pub fn task_ids_not_positive(id: i64) -> String {
    format!("task_ids must be positive integers (got {id})")
}

/// `timeout_seconds` out of range.
pub const WAIT_TIMEOUT_RANGE: &str = "timeout_seconds must be between 1 and 3600";

/// A per-call connection that failed.
pub fn daemon_unreachable(cause: &str) -> String {
    format!("sakusen daemon not reachable: {cause}")
}

/// A wait that failed after it started.
pub fn wait_failed(cause: &str) -> String {
    format!("wait failed: {cause}")
}

/// `validate_workflow` with a blank definition.
pub const WORKFLOW_YAML_REQUIRED: &str = "workflow_yaml is required";

/// `validate_workflow` when the project's configuration fails to load.
pub fn load_config_failed(project: &std::path::Path, cause: &str) -> String {
    format!("load config for {}: {cause}", project.display())
}
