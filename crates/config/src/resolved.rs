//! The merged configuration and how one tier is applied over another.

use crate::agents::{Agent, IMPLICIT_AGENT};
use crate::file::{
    AgentBody, GlobalFile, MergeBlock, MergeConflictsBlock, OptionsBlock, ProjectFile,
    SummarizerBlock, SyncPaths, TmuxBlock,
};
use crate::git::GitSettings;
use crate::messages;
use crate::file::Scalar;
use crate::retry::{RetryPolicy, parse_idle_timeout};

/// The idle timeout when no tier sets one.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// A step's timeout when it sets none or an unparseable one.
pub const DEFAULT_STEP_TIMEOUT: Duration = Duration::from_secs(30 * 60);
use domain::text::quote;
use crate::workflow::{Step, Workflow};
use domain::duration;
use domain::instance;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

/// The configuration after every tier is merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Default `commit`. Any string loads; only validation checks it.
    pub on_complete: String,
    /// Default empty. Any string loads.
    pub default_priority: String,
    /// `switch`, `nest` or empty, which means `switch`. Any string loads.
    pub tmux_nested_attach_behavior: String,
    /// Default empty.
    pub worktree_sync_paths: WorktreeSyncPaths,
    /// Default empty, project-shaped files only.
    pub tmux_setup_command: String,
    /// Default empty, project-shaped files only.
    pub worktree_setup_command: String,
    /// Default empty, project-shaped files only.
    pub worktree_setup_commands: Vec<String>,
    /// TUI list display options.
    pub options: DisplayOptions,
    /// Resolved workflows in list order.
    pub workflows: Vec<Workflow>,
    /// Agent records by slug, merged per slug across tiers.
    pub agents: BTreeMap<String, Agent>,
    /// Alias name to target reference.
    pub agent_aliases: BTreeMap<String, String>,
    /// `default_agent`; empty when unset.
    pub default_agent: String,
    /// Task poll cadence; default 5s.
    pub poll_interval: Duration,
    /// Worker limit; default 3.
    pub max_workers: i64,
    /// `git.base_branch`; empty when unset.
    pub base_branch: String,
    /// `git.branch_template`.
    pub branch_template: String,
    /// The verify, commit-message and checkpoint keys of `git:`.
    pub git: GitSettings,
    /// The merged top-level `idle_timeout`; `None` when no tier sets it.
    pub idle_timeout: Option<Duration>,
    /// The global and project tiers' retry policy.
    pub retry: RetryPolicy,
    /// The merge-conflict resolver block, replaced whole by a tier that sets
    /// it.
    pub merge_conflicts: MergeConflicts,
    /// The summarizer block, replaced whole by a tier that sets it.
    pub summarizer: Summarizer,
    /// Idle time before a tmux session hibernates; zero disables (default 4h).
    pub tmux_hibernate_after: Duration,
    /// Soft cap on live tmux sessions; zero disables (default 12).
    pub tmux_max_live_sessions: i64,
    /// How long a merge waits for a clean target; zero waits forever.
    pub merge_clean_target_timeout: Duration,
    /// Pathspecs whose changes do not make the target dirty.
    pub merge_ignore_paths: Vec<String>,
    /// The project root, when one was found.
    pub project_dir: Option<PathBuf>,
    /// Whether a project `.sakusen.yml` was loaded.
    pub project_config_found: bool,
    /// The `{{prompt.<name>}}` search roots, project tier first, global tier
    /// last.
    pub prompt_dirs: Vec<PathBuf>,
    /// The last loaded file's `routines:`; routines are bindings only and never
    /// merge across tiers.
    pub routines: Vec<crate::file::RoutineBody>,
    /// The merged `notifications:` switches; all false by default.
    pub notifications: crate::file::NotificationsBlock,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            on_complete: "commit".to_owned(),
            default_priority: String::new(),
            tmux_nested_attach_behavior: String::new(),
            worktree_sync_paths: WorktreeSyncPaths::default(),
            tmux_setup_command: String::new(),
            worktree_setup_command: String::new(),
            worktree_setup_commands: Vec::new(),
            options: DisplayOptions::default(),
            workflows: Vec::new(),
            agents: BTreeMap::new(),
            agent_aliases: BTreeMap::new(),
            default_agent: String::new(),
            poll_interval: Duration::from_secs(5),
            max_workers: 3,
            base_branch: String::new(),
            branch_template: instance::default_branch_template(),
            git: GitSettings::default(),
            idle_timeout: None,
            retry: RetryPolicy::default(),
            merge_conflicts: MergeConflicts::default(),
            summarizer: Summarizer::default(),
            tmux_hibernate_after: Duration::from_secs(4 * 60 * 60),
            tmux_max_live_sessions: 12,
            merge_clean_target_timeout: Duration::ZERO,
            merge_ignore_paths: Vec::new(),
            project_dir: None,
            project_config_found: false,
            prompt_dirs: Vec::new(),
            routines: Vec::new(),
            notifications: crate::file::NotificationsBlock::default(),
        }
    }
}

/// The `merge_conflicts:` block as merged. Empty strings are unset.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MergeConflicts {
    pub agent: String,
    pub timeout: String,
    pub prompt: String,
}

impl MergeConflicts {
    pub(crate) fn from_block(b: &MergeConflictsBlock) -> MergeConflicts {
        MergeConflicts {
            agent: b.agent.clone().unwrap_or_default(),
            timeout: b.timeout.as_ref().map(|t| t.0.clone()).unwrap_or_default(),
            prompt: b.prompt.clone().unwrap_or_default(),
        }
    }
}

/// The `summarizer:` block as merged.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Summarizer {
    pub agent: String,
    pub slug_agent: String,
    pub max_prompt_bytes: i64,
    pub title_prompt: String,
    pub slug_prompt: String,
}

impl Summarizer {
    fn from_block(b: &SummarizerBlock) -> Summarizer {
        Summarizer {
            agent: b.agent.clone().unwrap_or_default(),
            slug_agent: b.slug_agent.clone().unwrap_or_default(),
            max_prompt_bytes: b.max_prompt_bytes.unwrap_or_default(),
            title_prompt: b.title_prompt.clone().unwrap_or_default(),
            slug_prompt: b.slug_prompt.clone().unwrap_or_default(),
        }
    }
}

/// A non-negative duration key, with one error text for an unparsable
/// value and one for a negative value.
fn non_negative_duration(key: &str, text: &str) -> Result<Duration, String> {
    let d = duration::parse(text).map_err(|e| format!("invalid {key} {}: {e}", quote(text)))?;
    if d.0 < 0 {
        return Err(format!("invalid {key} {}: must not be negative", quote(text)));
    }
    Ok(d.positive().unwrap_or(Duration::ZERO))
}

/// Paths copied or linked into a task worktree.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeSyncPaths {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link: Vec<String>,
}

impl WorktreeSyncPaths {
    pub fn is_empty(&self) -> bool {
        self.copy.is_empty() && self.link.is_empty()
    }
}

/// Which palette the TUI uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeMode {
    /// Follow the terminal's background.
    #[default]
    Auto,
    Dark,
    Light,
}

/// The TUI's display settings: the task list's starting toggles and the
/// theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayOptions {
    /// Line numbers; default off.
    pub number: bool,
    /// Branch column; default off.
    pub branch: bool,
    /// Target column; default off.
    pub target: bool,
    /// Group by branch; default off. Applied from config files.
    pub branchview: bool,
    /// TUI animation; default on.
    pub animation: bool,
    /// Activity column; default on.
    pub activity: bool,
    /// P column; default on.
    pub priority: bool,
    /// Project column of the global view; default on.
    pub project: bool,
    /// Status column; default on.
    pub status: bool,
    /// Step column; default on.
    pub step: bool,
    /// Age column; default on.
    pub age: bool,
    /// Light or dark palette; default auto.
    pub theme: ThemeMode,
}

impl Default for DisplayOptions {
    fn default() -> DisplayOptions {
        DisplayOptions {
            number: false,
            branch: false,
            target: false,
            branchview: false,
            animation: true,
            activity: true,
            priority: true,
            project: true,
            status: true,
            step: true,
            age: true,
            theme: ThemeMode::Auto,
        }
    }
}

/// Overrides `target` with a non-empty value.
fn set_non_empty(target: &mut String, value: Option<&String>) {
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        target.clone_from(v);
    }
}

impl DisplayOptions {
    /// Applies the keys a tier sets; unset keys keep the lower tier's value.
    pub(crate) fn apply(&mut self, block: Option<&OptionsBlock>) -> Result<(), String> {
        let Some(block) = block else { return Ok(()) };
        let set = |target: &mut bool, value: Option<bool>| {
            if let Some(v) = value {
                *target = v;
            }
        };
        set(&mut self.number, block.number);
        set(&mut self.branch, block.branch);
        set(&mut self.target, block.target);
        set(&mut self.branchview, block.branchview);
        set(&mut self.animation, block.animation);
        set(&mut self.activity, block.activity);
        set(&mut self.priority, block.priority);
        set(&mut self.project, block.project);
        set(&mut self.status, block.status);
        set(&mut self.step, block.step);
        set(&mut self.age, block.age);
        match block.theme.as_deref().unwrap_or_default() {
            "" => {}
            "auto" => self.theme = ThemeMode::Auto,
            "dark" => self.theme = ThemeMode::Dark,
            "light" => self.theme = ThemeMode::Light,
            other => return Err(messages::invalid_options_theme(other)),
        }
        Ok(())
    }
}

impl WorktreeSyncPaths {
    pub(crate) fn from_file(paths: Option<&SyncPaths>) -> WorktreeSyncPaths {
        let paths = paths.cloned().unwrap_or_default();
        WorktreeSyncPaths {
            copy: paths.copy.unwrap_or_default(),
            link: paths.link.unwrap_or_default(),
        }
    }
}

impl Config {
    /// Applies the global daemon file's keys.
    pub(crate) fn apply_global(&mut self, file: &GlobalFile) -> Result<(), String> {
        set_non_empty(
            &mut self.tmux_nested_attach_behavior,
            file.tmux_nested_attach_behavior.as_ref(),
        );
        if let Some(n) = file.notifications {
            self.notifications = n;
        }
        self.options.apply(file.options.as_ref())?;
        self.apply_runtime(
            file.agents.as_ref(),
            file.agent_aliases.as_ref(),
            file.default_agent.as_ref(),
            file.poll_interval.as_ref(),
            file.max_workers,
        )?;
        self.apply_roles(file.merge_conflicts.as_ref(), file.summarizer.as_ref());
        self.apply_tmux(file.tmux.as_ref())?;
        self.retry = self.retry.apply(file.retry.as_ref())?;
        self.apply_idle_timeout("global", file.idle_timeout.as_ref())?;
        self.apply_merge(file.merge.as_ref())
    }

    /// Replaces the role blocks a tier sets.
    fn apply_roles(&mut self, mc: Option<&MergeConflictsBlock>, sum: Option<&SummarizerBlock>) {
        if let Some(b) = mc {
            self.merge_conflicts = MergeConflicts::from_block(b);
        }
        if let Some(b) = sum {
            self.summarizer = Summarizer::from_block(b);
        }
    }

    /// Applies one tier's `tmux:` block per field.
    pub(crate) fn apply_tmux(&mut self, block: Option<&TmuxBlock>) -> Result<(), String> {
        let Some(b) = block else { return Ok(()) };
        if let Some(text) = b.hibernate_after.as_ref().map(|t| t.0.as_str()).filter(|t| !t.is_empty()) {
            self.tmux_hibernate_after = non_negative_duration("tmux.hibernate_after", text)?;
        }
        if let Some(n) = b.max_live_sessions {
            if n < 0 {
                return Err(format!("invalid tmux.max_live_sessions {n}: must not be negative"));
            }
            self.tmux_max_live_sessions = n;
        }
        Ok(())
    }

    /// Applies one tier's `merge:` block per field.
    pub(crate) fn apply_merge(&mut self, block: Option<&MergeBlock>) -> Result<(), String> {
        let Some(b) = block else { return Ok(()) };
        if let Some(text) = b
            .clean_target_timeout
            .as_ref()
            .map(|t| t.0.as_str())
            .filter(|t| !t.is_empty())
        {
            self.merge_clean_target_timeout =
                non_negative_duration("merge.clean_target_timeout", text)?;
        }
        let paths = b.ignore_paths.as_deref().unwrap_or_default();
        if let Some(i) = paths.iter().position(|p| p.trim().is_empty()) {
            return Err(format!("invalid merge.ignore_paths[{i}]: pattern must not be empty"));
        }
        if !paths.is_empty() {
            self.merge_ignore_paths = paths.to_vec();
        }
        Ok(())
    }

    /// Applies one tier's top-level `idle_timeout`; empty inherits.
    pub(crate) fn apply_idle_timeout(&mut self, tier: &str, value: Option<&Scalar>) -> Result<(), String> {
        let Some(text) = value.map(|v| v.0.as_str()).filter(|t| !t.is_empty()) else {
            return Ok(());
        };
        let d = parse_idle_timeout(text).map_err(|e| format!("{tier}: {e}"))?;
        self.idle_timeout = Some(d);
        Ok(())
    }

    /// The tmux setup command for a session of `workflow`: the workflow's own
    /// when set, else the merged tiers'. Workflow-less sessions pass `None`.
    pub fn tmux_setup_for<'a>(&'a self, workflow: Option<&'a Workflow>) -> &'a str {
        match workflow {
            Some(w) if !w.tmux_setup_command.is_empty() => &w.tmux_setup_command,
            _ => &self.tmux_setup_command,
        }
    }

    /// A step's idle timeout: the step's, then the workflow's, then the merged
    /// tiers', then 15 minutes; zero disables the watchdog.
    pub fn step_idle_timeout(&self, workflow: &Workflow, step: &Step) -> Duration {
        [step.idle_timeout.as_str(), workflow.idle_timeout.as_str()]
            .into_iter()
            .filter(|v| !v.is_empty())
            .find_map(|v| parse_idle_timeout(v).ok())
            .or(self.idle_timeout)
            .unwrap_or(DEFAULT_IDLE_TIMEOUT)
    }

    /// Keys both file shapes share: agents, aliases, `default_agent`,
    /// `poll_interval` and `max_workers`.
    fn apply_runtime(
        &mut self,
        agents: Option<&BTreeMap<String, AgentBody>>,
        aliases: Option<&BTreeMap<String, String>>,
        default_agent: Option<&String>,
        poll_interval: Option<&String>,
        max_workers: Option<i64>,
    ) -> Result<(), String> {
        for (slug, body) in agents.into_iter().flatten() {
            self.agents.insert(slug.clone(), Agent::from_body(body));
        }
        for (name, target) in aliases.into_iter().flatten() {
            self.agent_aliases.insert(name.clone(), target.clone());
        }
        set_non_empty(&mut self.default_agent, default_agent);
        if let Some(text) = poll_interval.filter(|t| !t.is_empty()) {
            let parsed = duration::parse(text).map_err(|e| messages::invalid_poll_interval(text, &e))?;
            if let Some(d) = parsed.positive() {
                self.poll_interval = d;
            }
        }
        if let Some(n) = max_workers.filter(|n| *n > 0) {
            self.max_workers = n;
        }
        Ok(())
    }

    /// The sync paths for a run of `workflow`: the workflow's when it sets any,
    /// else the project's.
    pub fn worktree_sync(&self, workflow: &Workflow) -> WorktreeSyncPaths {
        if workflow.worktree_sync_paths.is_empty() {
            self.worktree_sync_paths.clone()
        } else {
            workflow.worktree_sync_paths.clone()
        }
    }

    /// The setup commands for a run of `workflow`: the single form, then the
    /// list. Each form is resolved on its own; a non-empty workflow value wins.
    pub fn worktree_setup(&self, workflow: &Workflow) -> (String, Vec<String>) {
        let single = if workflow.worktree_setup_command.is_empty() {
            self.worktree_setup_command.clone()
        } else {
            workflow.worktree_setup_command.clone()
        };
        let list = if workflow.worktree_setup_commands.is_empty() {
            self.worktree_setup_commands.clone()
        } else {
            workflow.worktree_setup_commands.clone()
        };
        (single, list)
    }

    /// The `on_complete` a workflow ends with: its own, else the merged
    /// default.
    pub fn effective_on_complete(&self, workflow: &str) -> &str {
        self.workflows
            .iter()
            .find(|w| w.name == workflow && !w.on_complete.is_empty())
            .map_or(self.on_complete.as_str(), |w| w.on_complete.as_str())
    }

    /// The workflow a task runs (the strict lookup): an exact name, or for an
    /// empty name the first non-hidden workflow.
    pub fn workflow(&self, name: &str) -> Option<Workflow> {
        if name.is_empty() {
            // A hidden workflow is never the implicit default, and the strict
            // lookup finds nothing when no visible one exists.
            return self.workflows.iter().find(|w| !w.hidden).cloned();
        }
        self.workflows.iter().find(|w| w.name == name).cloned()
    }

    /// A step's agent reference: step, workflow, `default_agent`, then the
    /// implicit `claude`.
    pub fn step_agent_ref(&self, workflow: &Workflow, step: &Step) -> String {
        [step.agent.as_str(), workflow.agent.as_str(), self.default_agent.as_str()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(IMPLICIT_AGENT)
            .to_owned()
    }

    /// Whether a step runs a tmux-mode agent; a group never does.
    pub fn step_is_tmux(&self, workflow: &Workflow, step: &Step) -> bool {
        if step.kind != crate::workflow::StepKind::Agent {
            return false;
        }
        self.resolve_agent(&self.step_agent_ref(workflow, step))
            .is_some_and(|a| a.effective_mode() == Some(crate::agents::AgentMode::Tmux))
    }

    /// The headless agent that resolves merge conflicts, as its reference and
    /// record: `merge_conflicts.agent`, then the workflow's agent,
    /// `default_agent` and `claude`. A tmux-mode agent reached through the
    /// cascade falls back to a headless `claude` record. The error is the bare
    /// cause.
    pub fn merge_conflict_agent(&self, workflow: &Workflow) -> Result<(String, Agent), String> {
        let headless = |a: &Agent| a.effective_mode() != Some(crate::agents::AgentMode::Tmux);
        let explicit = &self.merge_conflicts.agent;
        if !explicit.is_empty() {
            let Some(agent) = self.resolve_agent(explicit) else {
                return Err(format!(
                    "merge_conflicts.agent: unknown agent {} (no such slug under `agents:`)",
                    quote(explicit)
                ));
            };
            if !headless(agent) {
                return Err(format!(
                    "merge_conflicts.agent {} is tmux-mode: conflict resolution requires a headless agent",
                    quote(explicit)
                ));
            }
            return Ok((explicit.clone(), agent.clone()));
        }
        let slug = [workflow.agent.as_str(), self.default_agent.as_str()]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(IMPLICIT_AGENT)
            .to_owned();
        let Some(agent) = self.resolve_agent(&slug) else {
            return Err(crate::agents::no_agent_configured(&slug));
        };
        if headless(agent) {
            return Ok((slug, agent.clone()));
        }
        match self.resolve_agent(IMPLICIT_AGENT) {
            Some(fallback) if headless(fallback) => Ok((IMPLICIT_AGENT.to_owned(), fallback.clone())),
            _ => Err(format!(
                "workflow agent {} is tmux-mode and no headless {} agent is configured",
                quote(&slug),
                quote(IMPLICIT_AGENT)
            )),
        }
    }

    /// The record a reference resolves to. Loading has expanded variants,
    /// the composed references the configuration mentions and aliases into
    /// the registry, so this is a lookup by canonical key.
    pub fn resolve_agent(&self, reference: &str) -> Option<&Agent> {
        self.agents.get(&crate::agents::canonical_ref(reference)?)
    }

    /// Applies a project-shaped file's scalar keys. Workflows are resolved
    /// separately.
    pub(crate) fn apply_project(&mut self, file: &ProjectFile, tier: &str) -> Result<(), String> {
        set_non_empty(&mut self.on_complete, file.on_complete.as_ref());
        self.routines = file.routines.clone().unwrap_or_default();
        for r in &self.routines {
            crate::routines::validate_entry(r)?;
        }
        if let Some(n) = file.notifications {
            self.notifications = n;
        }
        set_non_empty(&mut self.default_priority, file.default_priority.as_ref());
        set_non_empty(
            &mut self.tmux_nested_attach_behavior,
            file.tmux_nested_attach_behavior.as_ref(),
        );
        let sync = WorktreeSyncPaths::from_file(file.worktree_sync_paths.as_ref());
        if !sync.is_empty() {
            self.worktree_sync_paths = sync;
        }
        set_non_empty(&mut self.tmux_setup_command, file.tmux_setup_command.as_ref());
        set_non_empty(&mut self.worktree_setup_command, file.worktree_setup_command.as_ref());
        let setup = crate::workflow::setup_list(file.worktree_setup_commands.as_deref());
        if !setup.is_empty() {
            self.worktree_setup_commands = setup;
        }
        self.options.apply(file.options.as_ref())?;
        if let Some(git) = &file.git {
            set_non_empty(&mut self.base_branch, git.base_branch.as_ref());
            set_non_empty(&mut self.branch_template, git.branch_template.as_ref());
            self.git.apply(git)?;
        }
        self.apply_runtime(
            file.agents.as_ref(),
            file.agent_aliases.as_ref(),
            file.default_agent.as_ref(),
            file.poll_interval.as_ref(),
            file.max_workers,
        )?;
        self.apply_roles(file.merge_conflicts.as_ref(), file.summarizer.as_ref());
        self.apply_tmux(file.tmux.as_ref())?;
        self.retry = self.retry.apply(file.retry.as_ref())?;
        self.apply_idle_timeout(tier, file.idle_timeout.as_ref())?;
        self.apply_merge(file.merge.as_ref())
    }

    /// A step's retry policy: the global and project tiers, then the workflow's
    /// block, then the step's, per field. Loading has checked every tier; a
    /// tier that fails to apply is skipped.
    pub fn step_retry(&self, workflow: &Workflow, step: &Step) -> RetryPolicy {
        [workflow.retry.as_ref(), step.retry.as_ref()]
            .into_iter()
            .fold(self.retry, |p, r| p.apply(r).unwrap_or(p))
    }

    /// The policy of a workflow with no step in view: the global and
    /// project tiers, then the workflow's block.
    pub fn workflow_retry(&self, workflow: &Workflow) -> RetryPolicy {
        self.retry.apply(workflow.retry.as_ref()).unwrap_or(self.retry)
    }

    /// Every workflow, step and branch resolves to a coherent policy
    /// against the merged tiers.
    pub(crate) fn check_step_retries(&self) -> Result<(), String> {
        self.workflows.iter().try_for_each(|w| self.check_workflow_retries(w))
    }

    /// [`Config::check_step_retries`] for one workflow.
    pub(crate) fn check_workflow_retries(&self, w: &Workflow) -> Result<(), String> {
        {
            let wp = self
                .retry
                .apply(w.retry.as_ref())
                .map_err(|e| messages::in_workflow(&w.name, &e))?;
            for step in &w.steps {
                for s in std::iter::once(step.clone()).chain(step.effective_branches()) {
                    wp.apply(s.retry.as_ref()).map_err(|e| {
                        format!("workflow {} step {}: {e}", quote(&w.name), quote(&s.name))
                    })?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_numbers_default_off_and_options_turn_them_on() {
        assert!(!DisplayOptions::default().number);
        let mut opts = DisplayOptions::default();
        opts.apply(Some(&OptionsBlock { number: Some(true), ..OptionsBlock::default() })).unwrap();
        assert!(opts.number);
    }

    #[test]
    fn animation_defaults_on_and_a_tier_turns_it_off() {
        let mut opts = DisplayOptions::default();
        assert!(opts.animation);
        opts.apply(Some(&OptionsBlock { number: Some(true), ..OptionsBlock::default() })).unwrap();
        assert!(opts.animation);
        opts.apply(Some(&OptionsBlock { animation: Some(false), ..OptionsBlock::default() })).unwrap();
        assert!(!opts.animation);
        opts.apply(Some(&OptionsBlock::default())).unwrap();
        assert!(!opts.animation);
    }

    #[test]
    fn activity_defaults_on_and_a_tier_turns_it_off() {
        let mut opts = DisplayOptions::default();
        assert!(opts.activity);
        opts.apply(Some(&OptionsBlock { animation: Some(false), ..OptionsBlock::default() })).unwrap();
        assert!(opts.activity);
        opts.apply(Some(&OptionsBlock { activity: Some(false), ..OptionsBlock::default() })).unwrap();
        assert!(!opts.activity);
        opts.apply(Some(&OptionsBlock::default())).unwrap();
        assert!(!opts.activity);
    }

    #[test]
    fn column_options_default_on_and_a_tier_turns_one_off() {
        let cols = |o: &DisplayOptions| [o.priority, o.project, o.status, o.step, o.age];
        let mut opts = DisplayOptions::default();
        assert_eq!(cols(&opts), [true; 5]);
        opts.apply(Some(&OptionsBlock { status: Some(false), ..OptionsBlock::default() })).unwrap();
        assert_eq!(cols(&opts), [true, true, false, true, true]);
        opts.apply(Some(&OptionsBlock::default())).unwrap();
        assert_eq!(cols(&opts), [true, true, false, true, true]);
        opts.apply(Some(&OptionsBlock { priority: Some(false), age: Some(false), ..OptionsBlock::default() })).unwrap();
        assert_eq!(cols(&opts), [false, true, false, true, false]);
    }

    fn theme(value: &str) -> OptionsBlock {
        OptionsBlock { theme: Some(value.to_owned()), ..OptionsBlock::default() }
    }

    #[test]
    fn theme_defaults_to_auto_and_a_higher_tier_overrides() {
        let mut opts = DisplayOptions::default();
        assert_eq!(opts.theme, ThemeMode::Auto);
        for (value, want) in [("dark", ThemeMode::Dark), ("light", ThemeMode::Light), ("auto", ThemeMode::Auto)] {
            opts.apply(Some(&theme(value))).unwrap();
            assert_eq!(opts.theme, want, "{value}");
        }
    }

    #[test]
    fn unset_or_empty_theme_inherits_and_toggles_stay_independent() {
        let mut opts = DisplayOptions::default();
        opts.apply(Some(&theme("light"))).unwrap();
        assert_eq!(opts, DisplayOptions { theme: ThemeMode::Light, ..DisplayOptions::default() });
        opts.apply(Some(&theme(""))).unwrap();
        opts.apply(None).unwrap();
        opts.apply(Some(&OptionsBlock { number: Some(true), ..OptionsBlock::default() })).unwrap();
        assert_eq!(opts, DisplayOptions { number: true, theme: ThemeMode::Light, ..DisplayOptions::default() });
    }

    #[test]
    fn unknown_theme_is_an_error() {
        for value in ["solarized", "Dark"] {
            assert_eq!(
                DisplayOptions::default().apply(Some(&theme(value))),
                Err(format!(r#"options.theme: invalid value "{value}" (must be "auto", "dark", or "light")"#))
            );
        }
    }
}
