//! The `list_workflows` reply. The MCP tool returns it as held output, so field
//! order is fixed. The step `mode` is not reported.

use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

/// The workflows of one project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListWorkflowsResponse {
    pub project_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_name: String,
    #[serde(default)]
    pub workflows: Vec<WorkflowSummary>,
}

/// One workflow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub checkout: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workdir: String,
    #[serde(default)]
    pub fully_spec: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub first_step_is_tmux: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepSummary>,
}

/// One step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepSummary {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub tmux: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub human: bool,
    #[serde(default, rename = "loop", skip_serializing_if = "is_false")]
    pub loop_step: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub advance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel: Option<ParallelSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout: Option<FanoutSummary>,
}

/// A fanout step with its defaults applied. Exactly one of `from` and `nodes` is set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutSummary {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<FanoutNodeSummary>,
    pub workflow: String,
    pub merge: String,
    pub require: String,
    pub retries: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_empty: bool,
}

/// One declared node with the step's workflow and retries applied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutNodeSummary {
    pub name: String,
    pub workflow: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    pub retries: i64,
}

/// A parallel group.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParallelSummary {
    pub require: String,
    #[serde(default)]
    pub branches: Vec<StepSummary>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// A non-fatal finding about a submitted definition:
/// `severity`, `message`, then `path` and `line` when
/// known. Held in `create_task` and `update_task` results.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowWarning {
    pub severity: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub line: i64,
}
