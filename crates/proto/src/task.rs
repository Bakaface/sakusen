//! The task record on the wire and in CLI JSON, and the task requests.
//!
//! Field order and the omitted empty fields are fixed, because
//! `tasks --json` is held output.

use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// RFC 3339 text with nanoseconds for a UTC instant: the fraction trimmed
/// of trailing zeros and omitted when zero, then `Z`.
pub fn rfc3339nano(t: Timestamp) -> String {
    let base = t.strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let nanos = t.subsec_nanosecond();
    if nanos == 0 {
        return format!("{base}Z");
    }
    let frac = format!("{nanos:09}");
    format!("{base}.{}Z", frac.trim_end_matches('0'))
}

/// Serde adapter for a required time as [`rfc3339nano`] text.
pub mod time {
    use super::*;

    pub fn serialize<S: Serializer>(t: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&rfc3339nano(*t))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Timestamp, D::Error> {
        let text = String::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// Serde adapter for an optional time as [`rfc3339nano`] text.
pub mod opt_time {
    use super::*;

    pub fn serialize<S: Serializer>(t: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
        match t {
            Some(t) => s.serialize_str(&rfc3339nano(*t)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Timestamp>, D::Error> {
        let text = Option::<String>::deserialize(d)?;
        text.map(|t| t.parse().map_err(serde::de::Error::custom)).transpose()
    }
}

/// The newest recorded tmux chat of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatInfo {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tmux_session_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub step_name: String,
}

/// An isolated parallel branch's worktree. `state` is
/// `provisioned` when the directory exists, otherwise `missing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchWorktreeInfo {
    pub path: String,
    pub git_branch: String,
    pub state: String,
}

/// How a task's branch relates to its target, for the TUI's branch diagram.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct BranchGraph {
    pub branch: String,
    pub target: String,
    /// `None` when the branch no longer exists (merged and deleted).
    #[serde(default)]
    pub ahead: Option<u32>,
    /// `None` when the branch no longer exists (merged and deleted).
    #[serde(default)]
    pub behind: Option<u32>,
    #[serde(default)]
    pub merged: bool,
}

/// Whether a task's changes could be read: `Gone` when its branch was
/// deleted and its recorded commits are not reachable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffState {
    #[default]
    Diff,
    Gone,
}

/// A task's changes against its target, file by file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiff {
    pub state: DiffState,
    #[serde(default)]
    pub files: Vec<DiffFile>,
    /// The diff includes the worktree's uncommitted and untracked changes.
    #[serde(default)]
    pub uncommitted: bool,
    /// Untracked files left out past the untracked-file cap.
    #[serde(default)]
    pub untracked_omitted: u32,
    /// Files left out past the file-count cap, which keeps the reply under
    /// the frame limit.
    #[serde(default)]
    pub files_omitted: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    #[default]
    Modified,
    Deleted,
    Renamed,
}

/// One file of a diff. A `binary` or `too_large` file has no hunks; a
/// `too_large` one keeps its line counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    pub path: String,
    /// The path before a rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: FileStatus,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub too_large: bool,
    #[serde(default)]
    pub added: u32,
    #[serde(default)]
    pub removed: u32,
    #[serde(default)]
    pub hunks: Vec<Hunk>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// The text after the hunk header's closing `@@`, usually the enclosing
    /// function.
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file`, marking the line before it.
    NoNewline,
}

/// One diff line, without its `+`, `-` or space marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    #[serde(default)]
    pub old_no: Option<u32>,
    #[serde(default)]
    pub new_no: Option<u32>,
    pub text: String,
}

/// The commits a task's diff covers, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCommits {
    pub state: DiffState,
    #[serde(default)]
    pub commits: Vec<CommitEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitEntry {
    pub sha: String,
    pub short: String,
    pub subject: String,
}

/// The task record. `published_items` and `fanout_children` are filled
/// only on `get_task`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    pub id: i64,
    pub project_id: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_path: String,
    pub title: String,
    pub input: String,
    pub slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow: String,
    /// The overlay applied to the task's named workflow; empty when none,
    /// and cleared when `continue_task` switches workflow.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow_overlay: String,
    /// Step or branch name to the text appended to its prompt at launch;
    /// set by `update_task`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub step_context: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_id: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub track: String,
    pub status: String,
    pub effective_status: String,
    pub priority: String,
    pub step_index: i64,
    pub current_step: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub loop_iteration: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch_name: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target_branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub checkout_branch: String,
    pub worktree: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worktree_path: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub worktree_detached: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workdir: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_message: String,
    /// Why a `pending` task waits on a `merge-failed` blocker and how to
    /// free it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stranded_reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_on: Vec<i64>,
    /// The origin this task follows up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_of: Option<i64>,
    #[serde(with = "time")]
    pub created_at: Timestamp,
    #[serde(default, with = "opt_time", skip_serializing_if = "Option::is_none")]
    pub started_at: Option<Timestamp>,
    #[serde(default, with = "opt_time", skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<Timestamp>,
    #[serde(default, with = "opt_time", skip_serializing_if = "Option::is_none")]
    pub not_before: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tmux_activity: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub step_attempts: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_failure_class: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub verify_note: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub verify_fix_for: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub workdir_held_by: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub step_human: bool,
    /// Branch name to its record status, only for workflows with a
    /// parallel group.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub branch_status: std::collections::BTreeMap<String, String>,
    /// Isolated branch name to its worktree, only for workflows with an
    /// isolated group and a task with a worktree.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub branch_worktrees: std::collections::BTreeMap<String, BranchWorktreeInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_chat: Option<ChatInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub periodic_id: Option<i64>,
    #[serde(default, with = "opt_time", skip_serializing_if = "Option::is_none")]
    pub hibernated_at: Option<Timestamp>,
    /// Step name to the items it published.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub published_items: std::collections::BTreeMap<String, Vec<PublishedItem>>,
    /// Every child the task's fanout steps spawned, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fanout_children: Vec<FanoutChildInfo>,
    /// Set on a fanout child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout_parent: Option<FanoutParentInfo>,
}

/// One item a step published for a fanout step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedItem {
    #[serde(default)]
    pub slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default)]
    pub input: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
}

/// A child a fanout step spawned for one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutChildInfo {
    pub step: String,
    pub slug: String,
    pub task_id: i64,
    pub status: String,
    pub attempts: i64,
}

/// The parent, fanout step and item a child was spawned for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutParentInfo {
    pub task_id: i64,
    pub step: String,
    pub item: String,
}

/// `create_task`. Omitted fields take their empty value;
/// `worktree` absent means the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateTaskRequest {
    pub title: String,
    pub slug: String,
    pub input: String,
    pub workflow: String,
    /// A workflow definition submitted with the task.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub workflow_yaml: String,
    /// An overlay applied to the named workflow for this task alone.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub workflow_overlay: String,
    pub priority: String,
    pub branch_name: String,
    pub target_branch: String,
    pub checkout_branch: String,
    pub project_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<bool>,
    pub workdir: String,
    /// The New Task form's branch mode: 0 new, 1 existing; absent means new.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_mode: Option<i64>,
    /// Save this request's worktree, branch mode and workflow as the
    /// project's New Task defaults.
    #[serde(skip_serializing_if = "is_false")]
    pub persist_defaults: bool,
    /// Skip the workflow for an interactive session.
    #[serde(skip_serializing_if = "is_false")]
    pub tmux_direct: bool,
    /// Absolute image paths, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    pub track: String,
    /// Tasks that must complete first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<i64>,
    /// The origin this task follows up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_up_of: Option<i64>,
    /// RFC3339; the CLI has already checked it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_before: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339nano_trims_fraction_zeros() {
        let t: Timestamp = "2026-01-02T03:04:05.120Z".parse().unwrap();
        assert_eq!(rfc3339nano(t), "2026-01-02T03:04:05.12Z");
        let t: Timestamp = "2099-01-01T00:00:00Z".parse().unwrap();
        assert_eq!(rfc3339nano(t), "2099-01-01T00:00:00Z");
    }

    #[test]
    fn workflow_overlay_is_omitted_when_empty() {
        let json = |t: &TaskInfo| serde_json::to_value(t).unwrap_or_default();
        assert!(json(&TaskInfo::default()).get("workflow_overlay").is_none());
        let t = TaskInfo { workflow_overlay: "remove: [a]\n".into(), ..TaskInfo::default() };
        assert_eq!(json(&t)["workflow_overlay"], "remove: [a]\n");
    }

    #[test]
    fn summary_serializes_as_summary() {
        let t = TaskInfo { summary: "done".into(), ..TaskInfo::default() };
        let json = serde_json::to_value(&t).unwrap_or_default();
        assert_eq!(json["summary"], "done");
        assert!(json.get("context").is_none());
    }

    #[test]
    fn step_context_follows_workflow_overlay_and_is_omitted_when_empty() {
        let text = serde_json::to_string(&TaskInfo::default()).unwrap();
        assert!(!text.contains("step_context"));
        let t = TaskInfo {
            workflow_overlay: "o".into(),
            step_context: BTreeMap::from([("two".to_owned(), "extra".to_owned())]),
            ..TaskInfo::default()
        };
        let text = serde_json::to_string(&t).unwrap();
        assert!(
            text.contains(r#""workflow_overlay":"o","step_context":{"two":"extra"}"#),
            "{text}"
        );
    }
}
