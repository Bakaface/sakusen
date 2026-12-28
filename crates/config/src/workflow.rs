//! Compiled workflows: the definition a task runs, stored as an immutable
//! snapshot when the task is created.

use crate::file::{FanoutBody, LoopBody, ParallelBody, Scalar, StepBody, StepEntry, WorkflowBody};
use crate::origin::{Provenance, Site, StepOrigin};
use crate::retry::Retry;
use serde::{Deserialize, Serialize};

/// A resolved workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workflow {
    pub name: String,
    /// Workflow-level agent; empty when unset.
    #[serde(default)]
    pub agent: String,
    /// Workflow-level `on_complete`; empty when unset.
    #[serde(default)]
    pub on_complete: String,
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Creation pins; empty or `None` when unset.
    #[serde(default)]
    pub pins: Pins,
    /// The workflow's `idle_timeout`; empty when unset.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub idle_timeout: String,
    /// The workflow's `retry:` block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// Human-readable metadata.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// `inline`, or the defining file's path; empty for the built-in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// An unreferenced workflow file: runnable by name, never the implicit
    /// default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Workflow-level `worktree-setup-command`; empty when unset.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worktree_setup_command: String,
    /// Workflow-level `worktree-setup-commands`; empty when unset.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktree_setup_commands: Vec<String>,
    /// Workflow-level `worktree-sync-paths`; empty when unset.
    #[serde(default, skip_serializing_if = "crate::WorktreeSyncPaths::is_empty")]
    pub worktree_sync_paths: crate::WorktreeSyncPaths,
    /// The workflow's `summarizer_prompt`; empty when unset.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summarizer_prompt: String,
    /// The `summarizer_prompt` as written, when the stored one has its includes
    /// expanded; the summarizer checks that its includes still resolve. Empty
    /// otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summarizer_prompt_source: String,
    /// Workflow-level `tmux-setup-command`; empty when unset.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tmux_setup_command: String,
    /// Workflow-level notification overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<crate::notify::NotificationOverrides>,
    /// The working-tree lock opt-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclusive_workdir: bool,
    /// Adopted from the global tier, so a project's `validate` never blames it
    /// for a global pin. Not part of the stored definition.
    #[serde(skip)]
    pub from_global: bool,
    /// The same-named global workflow's top-level steps that a workflow using
    /// bare step refs neither references nor redefines, in base order; read
    /// only by `sakusen validate`.
    #[serde(skip)]
    pub dropped_base_steps: Vec<String>,
    /// The files the parts come from. Not part of the stored definition.
    #[serde(skip)]
    pub provenance: Provenance,
}

/// Values a workflow pins at task creation.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pins {
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub worktree: Option<bool>,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub checkout: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub workdir: String,
}

/// One top-level step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub agent: String,
    /// The `timeout` text; empty means the 30-minute default.
    #[serde(default)]
    pub timeout: String,
    #[serde(default)]
    pub human: bool,
    #[serde(default)]
    pub summarization_strategy: String,
    pub kind: StepKind,
    /// The step's loop, run after it completes.
    #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
    pub loop_spec: Option<LoopSpec>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub idle_timeout: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summarization_prompt: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub advance: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub require_output: bool,
    /// The group block of a parallel step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel: Option<Parallel>,
    /// The step's `retry:` block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// The block of a fanout step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout: Option<Fanout>,
    /// The prompt as written, when the stored `prompt` has its includes
    /// expanded; launch checks that its includes still resolve. Empty
    /// otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt_source: String,
    /// The step mode echoed by `list_workflows`. The YAML key is unsupported,
    /// so only the built-in workflow sets it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
}

/// A fanout step's block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fanout {
    /// The earlier step whose published items become children; empty for
    /// the `nodes:` form.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// The child workflow; a node may override it.
    #[serde(default)]
    pub workflow: String,
    /// The child input template; empty means `{{item.input}}`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input: String,
    /// `base` (also when empty) or `parent`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub merge: String,
    /// `all` (also when empty), `any`, or an integer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub require: String,
    #[serde(default)]
    pub retries: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_empty: bool,
    /// The static `nodes:` form; empty for the `from:` form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<FanoutNode>,
}

/// One static fanout node.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutNode {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub workflow: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    /// The node's own retries; `None` takes the fanout's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retries: Option<i64>,
}

impl Fanout {
    /// A node's workflow, falling back to the step's.
    pub fn node_workflow(&self, node: &FanoutNode) -> String {
        if node.workflow.is_empty() { self.workflow.clone() } else { node.workflow.clone() }
    }

    /// Whether this is the `nodes:` form.
    pub fn is_nodes(&self) -> bool {
        !self.nodes.is_empty()
    }

    /// The child input template.
    pub fn effective_input(&self) -> &str {
        if self.input.is_empty() { "{{item.input}}" } else { &self.input }
    }

    /// `base` or `parent`.
    pub fn effective_merge(&self) -> &str {
        if self.merge.is_empty() { "base" } else { &self.merge }
    }

    /// The join policy as reported.
    pub fn effective_require(&self) -> &str {
        if self.require.is_empty() { "all" } else { &self.require }
    }

    /// How many of `n` children must complete.
    pub fn required_count(&self, n: usize) -> usize {
        match self.effective_require() {
            "all" => n,
            "any" => 1,
            v => v.parse().unwrap_or(n),
        }
    }

    /// A node's retries: its own, else the fanout's.
    pub fn node_retries(&self, node: &FanoutNode) -> i64 {
        node.retries.unwrap_or(self.retries)
    }

    /// The nodes as items, for ordering and the aggregate.
    pub fn node_items(&self) -> Vec<domain::fanout::Item> {
        self.nodes
            .iter()
            .map(|n| domain::fanout::Item {
                slug: n.name.clone(),
                title: n.name.clone(),
                input: String::new(),
                needs: n.needs.clone(),
            })
            .collect()
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// A parallel group's block.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parallel {
    /// `all` (also when empty), `any`, or an integer.
    #[serde(default)]
    pub require: String,
    /// `shared` (also when empty) or `worktree`.
    #[serde(default)]
    pub isolation: String,
    #[serde(default)]
    pub branches: Vec<Step>,
}

impl Parallel {
    /// The join policy as reported in errors.
    pub fn effective_require(&self) -> &str {
        if self.require.is_empty() { "all" } else { &self.require }
    }

    /// How many branches must complete.
    pub fn required_count(&self) -> usize {
        match self.effective_require() {
            "all" => self.branches.len(),
            "any" => 1,
            n => n.parse().unwrap_or(self.branches.len()),
        }
    }

    /// `shared` or `worktree`.
    pub fn effective_isolation(&self) -> &str {
        if self.isolation.is_empty() { "shared" } else { &self.isolation }
    }

    /// Whether each branch gets its own worktree.
    pub fn is_isolated(&self) -> bool {
        self.isolation == "worktree"
    }
}

impl Step {
    /// An agent step with only a name, for the pseudo-steps the engine runs
    /// outside a workflow (the conflict resolver).
    pub fn pseudo(name: &str) -> Step {
        Step::blank(name.to_owned(), StepKind::Agent)
    }

    fn blank(name: String, kind: StepKind) -> Step {
        Step {
            name,
            prompt: String::new(),
            agent: String::new(),
            timeout: String::new(),
            human: false,
            summarization_strategy: String::new(),
            kind,
            loop_spec: None,
            description: String::new(),
            idle_timeout: String::new(),
            summarization_prompt: String::new(),
            advance: String::new(),
            require_output: false,
            parallel: None,
            retry: None,
            fanout: None,
            prompt_source: String::new(),
            mode: String::new(),
        }
    }

    /// The group's branches with the group's `agent`, `timeout` and
    /// `idle_timeout` filled in where a branch sets none, and `last_message` as
    /// the default strategy.
    pub fn effective_branches(&self) -> Vec<Step> {
        let Some(p) = &self.parallel else {
            return Vec::new();
        };
        p.branches
            .iter()
            .map(|b| {
                let mut b = b.clone();
                let fill = |field: &mut String, group: &str| {
                    if field.is_empty() {
                        group.clone_into(field);
                    }
                };
                fill(&mut b.agent, &self.agent);
                fill(&mut b.timeout, &self.timeout);
                fill(&mut b.idle_timeout, &self.idle_timeout);
                fill(&mut b.summarization_strategy, BRANCH_STRATEGY);
                // A branch's own block replaces the group's.
                if b.retry.is_none() {
                    b.retry.clone_from(&self.retry);
                }
                b
            })
            .collect()
    }

    /// The summarization strategy. A branch's own default is filled in by
    /// [`Step::effective_branches`].
    pub fn effective_strategy(&self) -> &str {
        if self.summarization_strategy.is_empty() { "summarize_chat" } else { &self.summarization_strategy }
    }

    /// The prompt as the configuration wrote it, includes unexpanded.
    pub fn written_prompt(&self) -> &str {
        if self.prompt_source.is_empty() { &self.prompt } else { &self.prompt_source }
    }

    /// The names this step's slot claims: its own, then its branches' or
    /// its fanout nodes'.
    pub fn slot_names(&self) -> Vec<String> {
        let mut out = vec![self.name.clone()];
        out.extend(self.branch_names());
        if let Some(f) = &self.fanout {
            out.extend(f.nodes.iter().map(|n| n.name.clone()));
        }
        out
    }

    /// The names of the group's branches, empty for other steps.
    pub fn branch_names(&self) -> Vec<String> {
        self.parallel
            .iter()
            .flat_map(|p| p.branches.iter().map(|b| b.name.clone()))
            .collect()
    }
}

/// A step's loop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopSpec {
    /// The top-level step the loop jumps back to.
    pub goto: String,
    /// The number of passes the range runs at most.
    pub max_iterations: i64,
    /// `fail`, or `continue` (also when empty).
    #[serde(default)]
    pub on_max_iterations: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_condition: Option<ExitCondition>,
}

impl LoopSpec {
    /// `continue` or `fail`.
    pub fn effective_on_max_iterations(&self) -> &str {
        if self.on_max_iterations.is_empty() { "continue" } else { &self.on_max_iterations }
    }

    /// Whether reaching `max_iterations` without an exit fails the task.
    pub fn fails_at_max(&self) -> bool {
        self.on_max_iterations == "fail"
    }
}

/// A loop's exit conditions, checked in field order.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitCondition {
    #[serde(default)]
    pub step_output_empty: String,
    #[serde(default)]
    pub step_output_contains: String,
    #[serde(default)]
    pub marker: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub stdin_from: String,
    #[serde(default)]
    pub timeout: String,
}

fn compile_loop(body: &LoopBody) -> LoopSpec {
    LoopSpec {
        goto: body.goto.clone().unwrap_or_default(),
        max_iterations: body.max_iterations.unwrap_or(0),
        on_max_iterations: body.on_max_iterations.clone().unwrap_or_default(),
        exit_condition: body.exit_condition.as_ref().map(|e| ExitCondition {
            step_output_empty: e.step_output_empty.clone().unwrap_or_default(),
            step_output_contains: e.step_output_contains.clone().unwrap_or_default(),
            marker: e.marker.clone().unwrap_or_default(),
            command: e.command.clone().unwrap_or_default(),
            stdin_from: e.stdin_from.clone().unwrap_or_default(),
            timeout: e.timeout.clone().unwrap_or_default(),
        }),
    }
}

/// What a step runs. Agent steps and parallel groups are executed by this
/// build; the others fail the run with an explicit error rather than running
/// as agent steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Agent,
    Parallel,
    Fanout,
    Reference,
}

impl StepKind {
    /// The feature an unexecuted kind belongs to, for the run-time error.
    pub fn unsupported(self) -> Option<&'static str> {
        match self {
            StepKind::Agent => None,
            StepKind::Parallel => None,
            StepKind::Fanout => None,
            StepKind::Reference => Some("step references"),
        }
    }
}

/// Name of the built-in default workflow.
pub const BUILTIN_NAME: &str = "default";

/// The strategy of a parallel branch that sets none.
pub(crate) const BRANCH_STRATEGY: &str = "last_message";

impl Workflow {
    /// The built-in default workflow.
    pub fn builtin() -> Workflow {
        Workflow {
            name: BUILTIN_NAME.to_owned(),
            agent: String::new(),
            on_complete: String::new(),
            steps: vec![Step {
                prompt: "Implement the task described in this worktree's CLAUDE.md".to_owned(),
                mode: "automatic".to_owned(),
                ..Step::blank("implementing".to_owned(), StepKind::Agent)
            }],
            pins: Pins::default(),
            idle_timeout: String::new(),
            retry: None,
            description: String::new(),
            source: String::new(),
            hidden: false,
            worktree_setup_command: String::new(),
            worktree_setup_commands: Vec::new(),
            worktree_sync_paths: crate::WorktreeSyncPaths::default(),
            summarizer_prompt: String::new(),
            summarizer_prompt_source: String::new(),
            tmux_setup_command: String::new(),
            notifications: None,
            exclusive_workdir: false,
            from_global: false,
            dropped_base_steps: Vec::new(),
            provenance: Provenance::default(),
        }
    }

    /// The fanout steps whose `from:` names `source`, in workflow order.
    pub fn fanout_consumers(&self, source: &str) -> Vec<&Step> {
        self.steps
            .iter()
            .filter(|s| s.fanout.as_ref().is_some_and(|f| !f.is_nodes() && f.from == source))
            .collect()
    }

    /// The child workflows of every top-level fanout step, in step order:
    /// a `from:` fanout's workflow, or each node's effective workflow.
    /// Empty names are skipped.
    pub fn fanout_targets(&self) -> Vec<String> {
        let mut names = Vec::new();
        for f in self.steps.iter().filter(|s| s.kind == StepKind::Fanout).filter_map(|s| s.fanout.as_ref()) {
            if f.is_nodes() {
                names.extend(f.nodes.iter().map(|n| f.node_workflow(n)).filter(|n| !n.is_empty()));
            } else if !f.workflow.is_empty() {
                names.push(f.workflow.clone());
            }
        }
        names
    }

    /// Every name in the shared step namespace: each step, followed by its
    /// branches or fanout nodes.
    pub fn all_step_names(&self) -> Vec<String> {
        self.steps.iter().flat_map(Step::slot_names).collect()
    }

    /// The index of the last step an edit of a started task may not touch when
    /// its current step is `current`: that step, or the end of a loop whose
    /// target is at or before it.
    pub fn frozen_through(&self, current: usize) -> usize {
        let mut end = current.min(self.steps.len().saturating_sub(1));
        for (j, step) in self.steps.iter().enumerate().skip(current) {
            let Some(spec) = &step.loop_spec else { continue };
            if self.steps.iter().position(|s| s.name == spec.goto).is_some_and(|target| target <= current) {
                end = j;
            }
        }
        end
    }

    /// The first parallel group that gives each branch its own worktree.
    pub fn isolated_group(&self) -> Option<&str> {
        self.steps
            .iter()
            .find(|s| s.parallel.as_ref().is_some_and(|p| p.is_isolated()))
            .map(|s| s.name.as_str())
    }

    /// Where the first step or branch prompt references `{{task.input}}`:
    /// `step "<s>"` or `step "<s>" branch "<b>"`.
    pub fn task_input_ref(&self) -> Option<String> {
        const REF: &str = "{{task.input}}";
        for s in &self.steps {
            if s.written_prompt().contains(REF) {
                return Some(format!("step {}", domain::text::quote(&s.name)));
            }
            for b in s.parallel.iter().flat_map(|p| &p.branches) {
                if b.written_prompt().contains(REF) {
                    return Some(format!(
                        "step {} branch {}",
                        domain::text::quote(&s.name),
                        domain::text::quote(&b.name)
                    ));
                }
            }
        }
        None
    }

    /// Whether a fanout's `from:` names the top-level step `name`.
    pub fn is_fanout_source(&self, name: &str) -> bool {
        !self.fanout_consumers(name).is_empty()
    }

    /// Whether every New Task field is pinned, so the screen can be
    /// skipped.
    pub fn is_fully_spec(&self) -> bool {
        let p = &self.pins;
        match p.worktree {
            _ if p.input.is_empty() => false,
            None => false,
            Some(false) => true,
            Some(true) => (!p.branch.is_empty() || !p.checkout.is_empty()) && !p.target.is_empty(),
        }
    }

    /// Compiles a decoded inline definition named `name`.
    pub(crate) fn compile(name: String, body: &WorkflowBody) -> Workflow {
        let steps = body
            .steps
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(compile_step)
            .collect();
        Workflow {
            name,
            agent: body.agent.clone().unwrap_or_default(),
            on_complete: body.on_complete.clone().unwrap_or_default(),
            steps,
            pins: Pins {
                input: body.input.clone().unwrap_or_default(),
                worktree: body.worktree,
                branch: body.branch.clone().unwrap_or_default(),
                checkout: body.checkout.clone().unwrap_or_default(),
                target: body.target.clone().unwrap_or_default(),
                workdir: body.workdir.clone().unwrap_or_default(),
            },
            idle_timeout: body.idle_timeout.clone().map(|s| s.0).unwrap_or_default(),
            retry: body.retry.as_deref().cloned(),
            description: body.description.clone().unwrap_or_default(),
            source: "inline".to_owned(),
            hidden: false,
            worktree_setup_command: body.worktree_setup_command.clone().unwrap_or_default(),
            worktree_setup_commands: setup_list(body.worktree_setup_commands.as_deref()),
            worktree_sync_paths: crate::WorktreeSyncPaths::from_file(body.worktree_sync_paths.as_ref()),
            summarizer_prompt: body.summarizer_prompt.clone().unwrap_or_default(),
            summarizer_prompt_source: String::new(),
            tmux_setup_command: body.tmux_setup_command.clone().unwrap_or_default(),
            notifications: body.notifications.clone(),
            exclusive_workdir: body.exclusive_workdir.unwrap_or_default(),
            from_global: false,
            dropped_base_steps: Vec::new(),
            provenance: Provenance::default(),
        }
    }

    /// Records `site` as the definition of the workflow, every step, and the
    /// tracked keys `body` sets.
    pub(crate) fn defined_at(&mut self, site: &Site, body: &WorkflowBody) {
        self.provenance = Provenance {
            site: Some(site.clone()),
            base: None,
            steps: self.steps.iter().map(|s| (s.name.clone(), StepOrigin::Defined(site.clone()))).collect(),
            on_complete: body.on_complete.is_some().then(|| site.clone()),
            summarizer_prompt: body.summarizer_prompt.is_some().then(|| site.clone()),
        };
    }

    /// Takes from `base` every workflow-level field `body` leaves unset; a set
    /// field replaces the base's whole. A field added to [`WorkflowBody`] needs
    /// a line here.
    pub(crate) fn inherit(&mut self, base: &Workflow, body: &WorkflowBody) {
        fn take<T: Clone, U>(own: &mut T, base: &T, set: &Option<U>) {
            if set.is_none() {
                own.clone_from(base);
            }
        }
        take(&mut self.description, &base.description, &body.description);
        take(&mut self.agent, &base.agent, &body.agent);
        take(&mut self.on_complete, &base.on_complete, &body.on_complete);
        take(&mut self.pins.input, &base.pins.input, &body.input);
        take(&mut self.pins.worktree, &base.pins.worktree, &body.worktree);
        take(&mut self.pins.branch, &base.pins.branch, &body.branch);
        take(&mut self.pins.checkout, &base.pins.checkout, &body.checkout);
        take(&mut self.pins.target, &base.pins.target, &body.target);
        take(&mut self.pins.workdir, &base.pins.workdir, &body.workdir);
        take(&mut self.retry, &base.retry, &body.retry);
        take(&mut self.idle_timeout, &base.idle_timeout, &body.idle_timeout);
        take(
            &mut self.worktree_setup_command,
            &base.worktree_setup_command,
            &body.worktree_setup_command,
        );
        take(
            &mut self.worktree_setup_commands,
            &base.worktree_setup_commands,
            &body.worktree_setup_commands,
        );
        take(
            &mut self.worktree_sync_paths,
            &base.worktree_sync_paths,
            &body.worktree_sync_paths,
        );
        take(&mut self.summarizer_prompt, &base.summarizer_prompt, &body.summarizer_prompt);
        take(&mut self.tmux_setup_command, &base.tmux_setup_command, &body.tmux_setup_command);
        take(&mut self.notifications, &base.notifications, &body.notifications);
        take(&mut self.exclusive_workdir, &base.exclusive_workdir, &body.exclusive_workdir);
    }

    /// The stored form of this definition.
    pub fn snapshot(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| e.to_string())
    }

    /// Reads a definition stored by [`Workflow::snapshot`].
    pub fn from_snapshot(text: &str) -> Result<Workflow, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }
}

/// A decoded `worktree-setup-commands` list; a null item is an empty command,
/// which still counts in the numbering.
pub(crate) fn setup_list(list: Option<&[Option<String>]>) -> Vec<String> {
    list.unwrap_or_default()
        .iter()
        .map(|c| c.clone().unwrap_or_default())
        .collect()
}

fn compile_step(entry: &StepEntry) -> Step {
    match entry {
        StepEntry::Ref(name) => Step::blank(name.clone(), StepKind::Reference),
        StepEntry::Inline(body) => inline_step(body),
    }
}

impl Step {
    /// Replaces each field `patch` sets, except `prompt_append`, which is
    /// appended to the prompt after a blank line; nested blocks such as `loop`,
    /// `retry`, `parallel` and `fanout` are replaced whole. A field added to
    /// [`StepBody`] needs a line here.
    pub(crate) fn patch(&mut self, patch: &StepBody) {
        fn put<T, U>(own: &mut T, new: T, set: &Option<U>) {
            if set.is_some() {
                *own = new;
            }
        }
        let new = inline_step(patch);
        put(&mut self.prompt, new.prompt, &patch.prompt);
        if let Some(extra) = &patch.prompt_append {
            self.prompt = if self.prompt.is_empty() {
                extra.clone()
            } else {
                format!("{}\n\n{extra}", self.prompt)
            };
        }
        put(&mut self.agent, new.agent, &patch.agent);
        put(&mut self.timeout, new.timeout, &patch.timeout);
        put(&mut self.human, new.human, &patch.human);
        put(
            &mut self.summarization_strategy,
            new.summarization_strategy,
            &patch.summarization_strategy,
        );
        put(&mut self.loop_spec, new.loop_spec, &patch.loop_block);
        put(&mut self.description, new.description, &patch.description);
        put(&mut self.idle_timeout, new.idle_timeout, &patch.idle_timeout);
        put(
            &mut self.summarization_prompt,
            new.summarization_prompt,
            &patch.summarization_prompt,
        );
        put(&mut self.advance, new.advance, &patch.advance);
        put(&mut self.require_output, new.require_output, &patch.require_output);
        put(&mut self.parallel, new.parallel, &patch.parallel);
        put(&mut self.retry, new.retry, &patch.retry);
        put(&mut self.fanout, new.fanout, &patch.fanout);
        if patch.parallel.is_some() || patch.fanout.is_some() {
            self.kind = if self.fanout.is_some() {
                StepKind::Fanout
            } else {
                StepKind::Parallel
            };
        }
    }
}

/// Compiles an inline step mapping.
pub(crate) fn compile_inline_step(body: &StepBody) -> Step {
    inline_step(body)
}

fn compile_parallel(body: &ParallelBody) -> Parallel {
    Parallel {
        require: body.require.clone().map(|r| r.0).unwrap_or_default(),
        isolation: body.isolation.clone().unwrap_or_default(),
        branches: body
            .branches
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(compile_step)
            .collect(),
    }
}

fn inline_step(body: &StepBody) -> Step {
    // A fanout block wins, so its step reports a stray `parallel:`.
    let kind = if body.fanout.is_some() {
        StepKind::Fanout
    } else if body.parallel.is_some() {
        StepKind::Parallel
    } else {
        StepKind::Agent
    };
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    Step {
        name: text(&body.name),
        prompt: text(&body.prompt),
        agent: text(&body.agent),
        timeout: text(&body.timeout),
        human: body.human.unwrap_or(false),
        summarization_strategy: text(&body.summarization_strategy),
        kind,
        loop_spec: body.loop_block.as_deref().map(compile_loop),
        description: text(&body.description),
        idle_timeout: body.idle_timeout.clone().map(|s| s.0).unwrap_or_default(),
        summarization_prompt: text(&body.summarization_prompt),
        advance: text(&body.advance),
        require_output: body.require_output.unwrap_or(false),
        parallel: body.parallel.as_ref().map(compile_parallel),
        retry: body.retry.as_deref().cloned(),
        fanout: body.fanout.as_ref().map(compile_fanout),
        prompt_source: String::new(),
        mode: String::new(),
    }
}

fn compile_fanout(body: &FanoutBody) -> Fanout {
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    let int = |v: &Option<Scalar>| v.as_ref().and_then(|s| s.0.trim().parse::<i64>().ok());
    Fanout {
        from: text(&body.from),
        workflow: text(&body.workflow),
        input: text(&body.input),
        merge: text(&body.merge),
        require: body.require.as_ref().map(|s| s.0.trim().to_owned()).unwrap_or_default(),
        retries: int(&body.retries).unwrap_or(0),
        allow_empty: body.allow_empty.unwrap_or(false),
        nodes: body
            .nodes
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|n| FanoutNode {
                name: text(&n.name),
                workflow: text(&n.workflow),
                input: text(&n.input),
                needs: n.needs.clone().unwrap_or_default(),
                retries: int(&n.retries),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_round_trips() {
        let w = Workflow::builtin();
        let text = w.snapshot().unwrap();
        assert_eq!(Workflow::from_snapshot(&text).unwrap(), w);
    }
}
