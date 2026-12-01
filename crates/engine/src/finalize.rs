//! Finalization and the `on_complete` actions, and the pre-merge verify command.
//!
//! Under `git.verify_on_failure: ignore` or `fix_task` a failed verify merges anyway, and a failed
//! or flaky merged tip gets a verify note (see `verify_report`). Rebase conflicts are resolved by
//! the resolver agent (see `conflicts`). The commit message command is in `commit_message`. This
//! module also holds the target checkout rules, the `merge-blocked` wait and landing in a task
//! worktree or on a branch ref checked out nowhere. There is no per-repository merge actor: two
//! tasks fast-forwarding one repository at once are kept correct only by `--ff-only`, the
//! compare-and-swap ref update, the readiness re-check and the rebase retry.

use crate::commitmsg;
use crate::run::RunContext;
use crate::tasklog::TaskLog;
use crate::verify;
use crate::verify_report::{self, Outcome, Report};
use config::{Config, GitSettings, Workflow};
use domain::task::{Status, commit_message};
use std::path::{Path, PathBuf};
use exec::shell::{self, Gate, GateEnd, SplitEnd};
use std::collections::BTreeMap;
use std::time::Duration;
use store::{Store, Task};
use tokio_util::sync::CancellationToken;

/// Counted fast-forward attempts.
const MERGE_ATTEMPTS: u32 = 3;

/// Uncounted rebase rounds per merge after the base moved again.
const MAX_REBASE_ROUNDS: u32 = 10;

/// How often a `merge-blocked` task re-checks its target.
const BLOCKED_RECHECK: Duration = Duration::from_secs(10);

/// At most this many uncommitted entries are named in a blocked reason.
const MAX_BLOCKING_PATHS_SHOWN: usize = 10;

struct Finalizer<'a> {
    ctx: &'a RunContext,
    cfg: &'a Config,
    workflow: &'a Workflow,
    git: &'a GitSettings,
    task: Task,
    root: PathBuf,
    target: String,
    tlog: &'a TaskLog,
    /// The project's name, for the merge-blocked notification.
    project: String,
}

/// Where a merge lands and whether it can land now.
struct Readiness {
    /// Meaningless when `blocker` is set.
    landing: Landing,
    /// Why the merge must wait; empty when the checkout is ready.
    blocker: String,
    /// The uncommitted entries behind a dirty-checkout blocker.
    paths: Vec<String>,
}

/// Where a fast-forward is written.
enum Landing {
    /// `git merge --ff-only` in this checkout.
    Checkout(PathBuf),
    /// A compare-and-swap of the branch ref; the target is checked out nowhere.
    Ref,
}

/// The project's base branch: `git.base_branch`, else `main`.
fn base_branch(cfg: &Config) -> &str {
    if cfg.base_branch.is_empty() { "main" } else { &cfg.base_branch }
}

/// The branch the task lands on. A follow-up's `target_branch` may have been set when its worktree
/// was created (`run::follow_up_base`).
pub(crate) fn target_branch(task: &Task, cfg: &Config) -> String {
    if task.target_branch.is_empty() { base_branch(cfg) } else { &task.target_branch }.to_owned()
}

/// The effective `on_complete` action: the workflow's, else the project's, else `none`.
pub(crate) fn action(workflow: &Workflow, cfg: &Config) -> String {
    [workflow.on_complete.as_str(), cfg.on_complete.as_str()]
        .into_iter()
        .find(|a| !a.is_empty())
        .unwrap_or("none")
        .to_owned()
}

/// What finalization will do, without doing it.
pub(crate) struct Plan {
    pub action: String,
    /// A commit or merge that the task's no-worktree mode skips.
    pub no_worktree: bool,
    /// A merge into a branch another task's worktree has checked out.
    pub parent_merge: bool,
    /// The verify command runs before the merge.
    pub verify_applies: bool,
}

/// Plans the task's finalization. The parent-branch check reads the
/// worktrees as they are now, as finalization will.
pub(crate) async fn plan(store: &Store, task: &Task, workflow: &Workflow, cfg: &Config) -> Plan {
    let action = action(workflow, cfg);
    let mut p = Plan { action, no_worktree: false, parent_merge: false, verify_applies: false };
    if p.action != "none" && !task.worktree {
        p.no_worktree = true;
        return p;
    }
    if p.action == "merge" {
        p.parent_merge = merges_into_task_branch(store, task, &target_branch(task, cfg)).await;
        p.verify_applies = !cfg.git.verify_command.is_empty() && (cfg.git.verify_parent_merges || !p.parent_merge);
    }
    p
}

impl Plan {
    /// `{{task.finalize}}`.
    pub(crate) fn describe(&self, task: &Task, target: &str) -> String {
        if self.action == "none" {
            return "nothing (on_complete: none)".to_owned();
        }
        if self.no_worktree {
            return "nothing (no-worktree mode: changes are left uncommitted in the working tree)".to_owned();
        }
        match self.action.as_str() {
            "commit" if task.branch.is_empty() => "commit to the task branch (no merge)".to_owned(),
            "commit" => format!("commit to the task branch {} (no merge)", task.branch),
            "merge" if self.parent_merge => format!("commit and merge into the parent task's branch {target}"),
            "merge" => format!("commit and merge into {target}"),
            other => format!("unknown on_complete action {other:?}"),
        }
    }
}

/// Sets the finalization placeholders.
pub(crate) async fn set_vars(vars: &mut crate::prompt::Vars, store: &Store, task: &Task, workflow: &Workflow, cfg: &Config) {
    let plan = plan(store, task, workflow, cfg).await;
    vars.set("task.worktree", task.worktree.to_string());
    vars.set("task.finalize", plan.describe(task, &target_branch(task, cfg)));
    vars.set("git.verify_command", cfg.git.verify_command.clone());
    vars.set("git.verify_applies", plan.verify_applies.to_string());
}

/// A task worktree other than the merging task's that has the target
/// branch checked out: a child landing on its parent's branch.
struct TargetWorktree {
    task_id: i64,
    path: PathBuf,
    status: Status,
}

/// The project's task worktrees, other than `task`'s, that have `target`
/// checked out now. Git checks a branch out in at most one worktree, so a
/// stale or switched path is skipped.
async fn target_worktree(store: &Store, task: &Task, target: &str) -> Option<TargetWorktree> {
    let tasks = store.project_tasks(task.project_id).await.ok()?;
    for t in tasks {
        if t.id == task.id || !t.worktree || t.worktree_path.is_empty() || t.branch != target {
            continue;
        }
        let path = PathBuf::from(&t.worktree_path);
        if exec::git::current_branch(&path).await.is_ok_and(|b| b == target) {
            return Some(TargetWorktree { task_id: t.id, path, status: t.status });
        }
    }
    None
}

async fn merges_into_task_branch(store: &Store, task: &Task, target: &str) -> bool {
    target_worktree(store, task, target).await.is_some()
}

/// Whether `path` lies under the directory holding the repository's task worktrees. Git prints
/// worktree paths resolved, so both sides are canonicalized.
fn in_task_worktrees(root: &Path, path: &Path) -> bool {
    let dir = domain::instance::repo_worktrees_dir(root);
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canonical(path).starts_with(canonical(&dir))
}

/// Whether a task's worktree may be fast-forwarded: only while nothing of
/// that task can be writing to it.
fn accepts_merges(status: Status) -> bool {
    matches!(
        status,
        Status::AwaitingChildren | Status::AwaitingApproval | Status::Completed | Status::Failed | Status::MergeFailed
    )
}

/// The context note of a no-worktree task whose merge was skipped.
const SKIPPED_MERGE_NOTE: &str = "Finalization note: on_complete: merge was skipped — no-worktree mode; nothing was committed or merged, and the changes are left uncommitted in the working tree.";

/// `context` with `note` appended after a blank line, or `None` when it already holds the note.
fn with_note(context: &str, note: &str) -> Option<String> {
    if context.contains(note) {
        return None;
    }
    if context.is_empty() {
        return Some(note.to_owned());
    }
    Some(format!("{context}\n\n{note}"))
}

/// The no-change fast-track: a worktree task whose checkout holds no meaningful change skips
/// `on_complete` and the summarizer; its worktree and branch go and it is `completed`. Returns
/// whether it fast-tracked. A failed check means full finalization.
pub(crate) async fn fast_track(ctx: &RunContext, task: &Task, root: &Path) -> Result<bool, String> {
    if !task.worktree || task.worktree_path.is_empty() {
        return Ok(false);
    }
    let worktree = PathBuf::from(&task.worktree_path);
    match exec::git::has_meaningful_changes(&worktree).await {
        Ok(false) => {}
        Ok(true) => return Ok(false),
        Err(e) => {
            (ctx.log)(&format!(
                "Warning: failed to check for meaningful changes for task #{}: {e}",
                task.id
            ));
            return Ok(false);
        }
    }
    (ctx.log)(&format!(
        "Task #{}: no meaningful changes detected, fast-tracking to completed",
        task.id
    ));
    let warn = |e: String| (ctx.log)(&format!("Warning: cleanup for task #{}: {e}", task.id));
    crate::parallel::remove_task_isolated_branches(&ctx.store, root, task, &*ctx.log).await;
    if let Err(e) = exec::git::remove_worktree(root, &worktree).await {
        warn(e);
    }
    if task.checkout_branch.is_empty()
        && !task.branch.is_empty()
        && let Err(e) = exec::git::delete_branch(root, &task.branch).await
    {
        warn(e);
    }
    if let Err(e) = ctx.store.set_worktree_path(task.id, String::new()).await {
        warn(e.to_string());
    }
    ctx.store
        .set_status(task.id, Status::Completed)
        .await
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// Fast-tracks a task whose last tmux step is being advanced, when its checkout has no meaningful
/// change.
pub async fn fast_track_task(ctx: &RunContext, id: i64) -> Result<bool, String> {
    let store = &ctx.store;
    let task = store.get_task(id).await.map_err(|e| e.to_string())?;
    let project = store.get_project(task.project_id).await.map_err(|e| e.to_string())?;
    let root = PathBuf::from(&project.path);
    fast_track(ctx, &task, &root).await
}

/// Runs finalization once every step has succeeded.
pub(crate) async fn finalize(
    ctx: &RunContext,
    id: i64,
    workflow: &Workflow,
    cfg: &Config,
    root: &Path,
    tlog: &TaskLog,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let store = &ctx.store;
    store.set_status(id, Status::Finalizing).await.map_err(|e| e.to_string())?;
    let task = store.get_task(id).await.map_err(|e| e.to_string())?;
    let project = store.get_project(task.project_id).await.map(|p| p.name).unwrap_or_default();
    let f = Finalizer {
        ctx,
        cfg,
        workflow,
        git: &cfg.git,
        target: target_branch(&task, cfg),
        task,
        root: root.to_path_buf(),
        tlog,
        project,
    };
    f.log(&format!("=== Finalization started for task #{id}: {} ===", f.task.title)).await;
    f.restore_worktree().await;
    // Changed files are listed before `on_complete`, because a merged branch no longer differs from
    // its base.
    let diff_stat = f.pre_merge_diff_stat().await;
    let action = action(workflow, cfg);
    // A note left by an earlier finalization must not survive a merge whose tip verified cleanly.
    if !f.task.verify_note.is_empty()
        && let Err(e) = store.set_verify_note(id, String::new()).await
    {
        f.log(&format!("Warning: failed to clear previous verify note: {e}")).await;
    }
    f.log(&format!("Running on_complete action: {action}")).await;
    let verify_note = match f.on_complete(&action, cancel).await {
        Ok(Some(report)) => verify_report::record(ctx, f.git, &f.task, &report, tlog).await,
        Ok(None) => String::new(),
        Err(e) => {
            f.log(&format!("Error: on_complete failed: {e}")).await;
            store.merge_failed(id, e).await.map_err(|e| e.to_string())?;
            return Ok(());
        }
    };
    // A single-step workflow's context becomes the task's; otherwise the final summary runs.
    if !f.promote_single_step().await {
        if let Err(e) = store.set_status(id, Status::Summarizing).await {
            f.log(&format!("Warning: failed to set summarizing status: {e}")).await;
        }
        f.log("Running summarizer...").await;
        match f.summarize(&diff_stat, cancel).await {
            Ok(()) => f.log("Summarizer completed").await,
            Err(e) => f.log(&format!("Warning: summarizer failed: {e}")).await,
        }
    }
    if action == "merge" && !f.task.worktree {
        f.append_context_note(SKIPPED_MERGE_NOTE, "skipped-merge note").await;
    }
    if !verify_note.is_empty() {
        f.append_context_note(&verify_note, "verify note").await;
    }
    if action == "merge" && f.task.worktree {
        f.cleanup().await;
    }
    f.log("=== Finalization completed ===").await;
    store.set_status(id, Status::Completed).await.map_err(|e| e.to_string())?;
    Ok(())
}

impl Finalizer<'_> {
    /// The checkout's change list against its base, for the summary's
    /// fallback prompt; empty without a worktree or on failure.
    async fn pre_merge_diff_stat(&self) -> String {
        if !self.task.worktree || self.task.worktree_path.is_empty() {
            return String::new();
        }
        match exec::git::diff_stat(&self.worktree(), &self.target).await {
            Ok(stat) => stat,
            Err(e) => {
                self.log(&format!(
                    "Warning: failed to compute pre-merge diff stat for task #{}: {e}",
                    self.task.id
                ))
                .await;
                String::new()
            }
        }
    }

    /// Promotes the only step's trimmed context to the task context. Returns whether it did.
    async fn promote_single_step(&self) -> bool {
        let [only] = self.workflow.steps.as_slice() else {
            return false;
        };
        let id = self.task.id;
        let context = match self.ctx.store.step_context(id, only.name.clone()).await {
            Ok(c) => c.trim().to_owned(),
            Err(e) => {
                self.log(&format!(
                    "Warning: failed to read step {} context for promotion: {e}",
                    domain::text::quote(&only.name)
                ))
                .await;
                return false;
            }
        };
        if context.is_empty() {
            return false;
        }
        let chars = context.len();
        if let Err(e) = self.ctx.store.update_context(id, context).await {
            self.log(&format!(
                "Warning: failed to promote step {} context to task #{id}: {e}",
                domain::text::quote(&only.name)
            ))
            .await;
            return false;
        }
        self.log(&format!(
            "Promoted step {} context to task #{id} context ({chars} chars); skipping cross-step summarizer",
            domain::text::quote(&only.name)
        ))
        .await;
        true
    }

    /// The final task summary: its trimmed answer replaces the task context; a blank one leaves it.
    async fn summarize(&self, diff_stat: &str, cancel: &CancellationToken) -> Result<(), String> {
        let id = self.task.id;
        let store = &self.ctx.store;
        let task = store.get_task(id).await.map_err(|e| e.to_string())?;
        // Top-level steps only: a parallel group's context already holds
        // its branches.
        let stored = match store.step_contexts(id).await {
            Ok(c) => c,
            Err(e) => {
                self.log(&format!("Warning: failed to get step contexts for task #{id}: {e}")).await;
                BTreeMap::new()
            }
        };
        let contexts: Vec<(&str, &str)> = self
            .workflow
            .steps
            .iter()
            .filter_map(|s| stored.get(&s.name).map(|c| (s.name.as_str(), c.as_str())))
            .collect();
        let diff_stat = diff_stat.trim();
        if contexts.is_empty() && diff_stat.is_empty() {
            self.log(&format!("No step contexts or changes found for task #{id}, skipping summarizer"))
                .await;
            return Ok(());
        }
        let prompt = if !self.workflow.summarizer_prompt.is_empty() {
            // The stored prompt has its includes expanded at creation; its source's includes must
            // still resolve now.
            let source = &self.workflow.summarizer_prompt_source;
            if config::prompts::has_include(source) {
                let (source, dirs) = (source.clone(), self.cfg.prompt_dirs.clone());
                tokio::task::spawn_blocking(move || config::prompts::expand_includes(&source, &dirs))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r)
                    .map_err(|e| format!("workflow {}: summarizer_prompt: {e}", domain::text::quote(&self.workflow.name)))?;
            }
            let mut vars = crate::prompt::Vars::default();
            vars.set("task.id", id.to_string());
            vars.set("task.title", task.title.clone());
            vars.set("task.input", task.input.clone());
            vars.set("task.context", task.context.clone());
            vars.set("task.slug", task.slug.clone());
            vars.set("task.branch", task.branch.clone());
            for (name, context) in &contexts {
                vars.set_step(name, *context);
            }
            crate::prompt::render(&self.workflow.summarizer_prompt, &vars)
        } else if !contexts.is_empty() {
            let passes = match store.step_passes(id).await {
                Ok(p) => p,
                Err(e) => {
                    self.log(&format!("Warning: failed to get step passes for task #{id}: {e}")).await;
                    BTreeMap::new()
                }
            };
            let mut p = format!(
                "Summarize the progress made on task #{id}: {}\n\nUse the context from the following task step contexts:\n\n",
                task.title
            );
            for (name, context) in &contexts {
                p.push_str(&format!("### {name}\n\n{context}\n\n"));
                if let Some(records) = passes.get(*name) {
                    p.push_str(&pass_digest(name, records));
                }
            }
            p.push_str(
                "Provide a concise but comprehensive summary of what was accomplished, any decisions made, \
                 and the current state of the implementation. This summary will be used as context for future work on this task.",
            );
            p
        } else {
            format!(
                "Summarize the progress made on task #{id}: {}\n\nThe task input was:\n{}\n\nThe following files were changed:\n\n```\n{diff_stat}\n```\n\n\
                 Read the changed files listed above and review the actual code to understand what was implemented. \
                 Do NOT guess or assume — base your summary on the actual file contents and git changes in this repository. \
                 Provide a concise summary of what was accomplished. This summary will be used as context for future work on this task.",
                task.title, task.input
            )
        };
        self.log(&format!("Running summarizer for task #{id}")).await;
        let summary = self
            .summarizer_call(&prompt, cancel)
            .await
            .map_err(|e| format!("summarizer invocation failed: {e}"))?;
        let summary = summary.trim();
        if summary.is_empty() {
            self.log(&format!("Summarizer produced empty output for task #{id}")).await;
            return Ok(());
        }
        store
            .update_context(id, summary.to_owned())
            .await
            .map_err(|e| format!("failed to store task context: {e}"))?;
        self.log(&format!("Summarizer completed for task #{id} ({} chars)", summary.len())).await;
        Ok(())
    }

    /// One `summarize` call through the summarizer agent's file contract, in the task's checkout,
    /// with no deadline of its own.
    async fn summarizer_call(&self, prompt: &str, cancel: &CancellationToken) -> Result<String, String> {
        let reference = self.cfg.summarizer.agent.trim();
        let agent = (!reference.is_empty())
            .then(|| self.cfg.resolve_agent(reference))
            .flatten()
            .ok_or_else(|| crate::capture::NO_SUMMARIZER.to_owned())?;
        let cwd = if self.task.worktree_path.is_empty() {
            self.root.clone()
        } else {
            self.worktree()
        };
        let call = exec::sync::AgentCall {
            command: agent.command.clone(),
            env: agent.env.clone(),
            purpose: "summarize".to_owned(),
            project_path: self.root.to_string_lossy().into_owned(),
            cwd: Some(cwd),
        };
        exec::sync::run_agent(call, prompt, crate::run::step_timeout(""), cancel).await
    }

    async fn log(&self, text: &str) {
        if let Err(e) = self.tlog.line(text).await {
            (self.ctx.log)(&format!(
                "Warning: failed to write task log for task #{}: {e}",
                self.task.id
            ));
        }
    }

    /// Appends a note to the task context once, after the summarizer that replaces it; a failure is
    /// only logged.
    async fn append_context_note(&self, note: &str, label: &str) {
        let id = self.task.id;
        let store = &self.ctx.store;
        let result = match store.get_task(id).await {
            Ok(t) => match with_note(&t.context, note) {
                Some(context) => store.update_context(id, context).await.map(|()| true).map_err(|e| e.to_string()),
                None => Ok(false),
            },
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(true) => self.log(&format!("Recorded {label} in task context")).await,
            Ok(false) => {}
            Err(e) => self.log(&format!("Warning: failed to record {label} in task context: {e}")).await,
        }
    }

    fn worktree(&self) -> PathBuf {
        PathBuf::from(&self.task.worktree_path)
    }

    /// Appends the HEAD of `dir` to the task's commit history; a failure is only logged.
    async fn record_commit(&self, dir: &Path, what: &str) {
        self.record_hash(exec::git::head(dir).await, what).await;
    }

    /// Appends `hash` to the task's commit history; a failure is only logged.
    async fn record_hash(&self, hash: Result<String, String>, what: &str) {
        let id = self.task.id;
        let result = match hash {
            Ok(hash) => self.ctx.store.append_commit(id, hash).await.map_err(|e| e.to_string()),
            Err(e) => {
                (self.ctx.log)(&format!("Warning: failed to get {what} hash for task #{id}: {e}"));
                return;
            }
        };
        if let Err(e) = result {
            (self.ctx.log)(&format!("Warning: failed to record {what} for task #{id}: {e}"));
        }
    }

    /// Runs the `on_complete` action; a merge returns its tip's verify
    /// report when it is worth a note.
    async fn on_complete(&self, action: &str, cancel: &CancellationToken) -> Result<Option<Report>, String> {
        if !self.task.worktree {
            self.log(&format!(
                "No-worktree mode: leaving working tree as-is, skipping on_complete={}",
                domain::text::quote(action)
            ))
            .await;
            return Ok(None);
        }
        match action {
            "" | "none" => {
                self.log("No on_complete action configured, skipping").await;
                Ok(None)
            }
            "commit" => {
                self.squash_checkpoints().await?;
                self.log("Committing changes in worktree...").await;
                let message = self.commit_message(cancel).await;
                exec::git::commit_all(&self.worktree(), &message).await?;
                self.log("Commit completed").await;
                self.record_commit(&self.worktree(), "commit").await;
                Ok(None)
            }
            "merge" => self.merge(cancel).await,
            other => {
                self.log(&format!("Unknown on_complete action: {other}")).await;
                Ok(None)
            }
        }
    }

    /// The message for the worktree commit about to be made: the first line printed by
    /// `git.commit_message_command`, which gets the staged diff, else the title-derived one. The
    /// command never blocks a commit.
    async fn commit_message(&self, cancel: &CancellationToken) -> String {
        let fallback = commit_message(&self.task.title);
        let command = self.git.commit_message_command.clone();
        if command.is_empty() {
            return fallback;
        }
        let dir = self.worktree();
        let diff = match exec::git::stage_all(&dir).await {
            Ok(()) => exec::git::staged_diff(&dir).await,
            Err(e) => Err(e),
        };
        let diff = match diff {
            Ok(d) => d,
            Err(e) => return self.message_fallback(&format!("skipped ({e})"), fallback).await,
        };
        // Nothing staged: the commit is a no-op.
        if diff.is_empty() {
            return fallback;
        }
        self.log(&format!("Running commit message command: {command}")).await;
        let mut env = BTreeMap::from([
            ("SAKUSEN_TASK_ID".to_owned(), self.task.id.to_string()),
            ("SAKUSEN_TASK_TITLE".to_owned(), self.task.title.clone()),
            ("SAKUSEN_WORKTREE".to_owned(), self.task.worktree_path.clone()),
            ("SAKUSEN_PROJECT_PATH".to_owned(), self.root.to_string_lossy().into_owned()),
            ("SAKUSEN_PURPOSE".to_owned(), "commit_message".to_owned()),
        ]);
        if let Some(track) = self.task.track_id {
            env.insert("SAKUSEN_TRACK_ID".to_owned(), track.to_string());
        }
        let gate = Gate {
            shell: "bash",
            command,
            cwd: dir,
            env,
            stdin: commitmsg::cap_diff(&diff),
            timeout: Some(self.git.commit_message_timeout),
            strip_claudecode: false,
        };
        let (stdout, stderr, reason) = match shell::run_split(gate, cancel).await {
            Ok(SplitEnd::Exited { code: 0, stdout, stderr }) => (stdout, stderr, None),
            Ok(SplitEnd::Exited { code, stderr, .. }) => {
                (String::new(), stderr, Some(format!("exited with code {code}")))
            }
            Ok(SplitEnd::TimedOut { stderr }) => (
                String::new(),
                stderr,
                Some(format!(
                    "timed out after {}",
                    domain::duration::format(self.git.commit_message_timeout)
                )),
            ),
            Ok(SplitEnd::Cancelled) => (String::new(), String::new(), Some("interrupted".to_owned())),
            Err(e) => (String::new(), String::new(), Some(format!("failed: {e}"))),
        };
        if let Some(reason) = reason {
            let tail = verify::output_tail(&stderr, commitmsg::MAX_STDERR_LOG_BYTES);
            if !tail.is_empty() {
                self.log(&format!("Commit message command stderr (tail):\n{tail}")).await;
            }
            return self.message_fallback(&reason, fallback).await;
        }
        let message = commitmsg::first_line(&stdout);
        if message.is_empty() {
            return self.message_fallback("printed nothing", fallback).await;
        }
        self.log(&format!("Commit message: {message}")).await;
        message.to_owned()
    }

    async fn message_fallback(&self, reason: &str, fallback: String) -> String {
        self.log(&format!("Commit message command {reason}; using title-derived message"))
            .await;
        fallback
    }

    /// Folds the task's trailing checkpoint commits back into the index, so the final commit covers
    /// the whole task.
    async fn squash_checkpoints(&self) -> Result<(), String> {
        let n = exec::git::squash_trailing_checkpoints(&self.worktree(), self.task.id).await?;
        if n > 0 {
            self.log(&format!("Squashed {n} checkpoint commit(s) into the final commit")).await;
        }
        Ok(())
    }

    /// Commits, verifies, waits for a ready target and fast-forwards it, in the checkout holding
    /// it or, when none does, on its ref. Only the outcome of the tip that lands counts: a
    /// re-verify after a rebase replaces it.
    async fn merge(&self, cancel: &CancellationToken) -> Result<Option<Report>, String> {
        let branch = &self.task.branch;
        if branch.is_empty() {
            return Err("cannot merge: task branch name is empty".to_owned());
        }
        self.squash_checkpoints()
            .await
            .map_err(|e| format!("checkpoint squash failed: {e}"))?;
        self.log("Committing changes in worktree before merge...").await;
        let message = self.commit_message(cancel).await;
        exec::git::commit_all(&self.worktree(), &message)
            .await
            .map_err(|e| format!("commit failed: {e}"))?;
        let mut outcome = self.verify(cancel).await?;
        self.log(&format!("Checking target checkout is clean and on {}...", self.target)).await;
        self.wait_ready(cancel)
            .await
            .map_err(|e| format!("waiting for target branch: {e}"))?;
        self.log(&format!("Fast-forwarding {} to branch {branch}...", self.target)).await;
        let mut last = String::new();
        let mut rebased = false;
        let mut rounds = 0;
        let mut attempt = 1;
        let mut ref_logged = false;
        while attempt <= MERGE_ATTEMPTS {
            if attempt > 1 {
                self.log(&format!("Merge attempt {attempt}/{MERGE_ATTEMPTS}...")).await;
            }
            // Re-checked right before the fast-forward: the target may have been edited, switched
            // or resumed since the wait.
            let mut landed_in = None;
            let (ran, result) = match self.target_checkout().await {
                Err(e) => (false, Err(e)),
                Ok(r) if !r.blocker.is_empty() => {
                    self.log(&format!("target not ready: {}", r.blocker)).await;
                    self.wait_ready(cancel)
                        .await
                        .map_err(|e| format!("waiting for target branch: {e}"))?;
                    continue;
                }
                Ok(Readiness { landing: Landing::Checkout(dir), .. }) => {
                    let landed = match exec::git::merge_ff_only(&dir, branch).await {
                        Ok(()) => Ok(exec::git::head(&dir).await),
                        Err(e) => Err(e),
                    };
                    landed_in = Some(dir);
                    (true, landed)
                }
                Ok(Readiness { landing: Landing::Ref, .. }) => {
                    if !ref_logged {
                        ref_logged = true;
                        self.log(&format!(
                            "{} is not checked out anywhere; fast-forwarding its ref without a checkout",
                            self.target
                        ))
                        .await;
                    }
                    (true, self.fast_forward_ref().await.map(Ok))
                }
            };
            let e = match result {
                Ok(landed) => {
                    self.log("Merge successful").await;
                    let merged_commit = landed.clone().unwrap_or_default();
                    self.record_hash(landed, "base commit").await;
                    self.push(landed_in.as_deref()).await;
                    return Ok(self.verify_report(merged_commit, outcome).await);
                }
                Err(e) => e,
            };
            if rebased && ran && self.base_moved_past().await {
                if rounds >= MAX_REBASE_ROUNDS {
                    return Err(format!(
                        "merge failed: base branch kept moving: {} advanced after each of {MAX_REBASE_ROUNDS} successful rebases; last error: {e}",
                        self.target
                    ));
                }
                rounds += 1;
                (self.ctx.log)(&format!(
                    "Task #{}: {} moved during rebase; retrying without consuming an attempt (round {rounds}/{MAX_REBASE_ROUNDS}): {e}",
                    self.task.id, self.target
                ));
                self.log(&format!(
                    "Merge attempt {attempt}/{MERGE_ATTEMPTS} not counted: {} moved during rebase; retrying without consuming an attempt (round {rounds}/{MAX_REBASE_ROUNDS})",
                    self.target
                ))
                .await;
                if let Some(o) = self.refresh_and_reverify(cancel).await? {
                    outcome = Some(o);
                }
                continue;
            }
            self.log(&format!("Merge attempt {attempt}/{MERGE_ATTEMPTS} failed (counted): {e}")).await;
            last = e;
            if attempt == MERGE_ATTEMPTS {
                break;
            }
            if let Some(o) = self.refresh_and_reverify(cancel).await? {
                outcome = Some(o);
            }
            rebased = true;
            attempt += 1;
        }
        Err(format!("merge failed after {MERGE_ATTEMPTS} attempts: {last}"))
    }

    /// Pushes the target branch to `origin` under `git.push_after_merge`, after a merge into the
    /// main checkout or a follow-up's merge into its origin's branch when that branch is already
    /// on origin. Any other merge into a task's branch is not pushed. A rejected (non-fast-forward)
    /// or failed push is logged and never fails the task, since the merge has already landed.
    async fn push(&self, landed_in: Option<&Path>) {
        if !self.git.push_after_merge || !exec::git::has_origin(&self.root).await {
            return;
        }
        let main = landed_in == Some(self.root.as_path());
        if !main && !self.follow_up_into_origin_branch().await {
            return;
        }
        self.log(&format!("Pushing {} to origin...", self.target)).await;
        match exec::git::push_to_origin(&self.root, &self.target).await {
            Ok(()) => self.log("Push successful").await,
            Err(e) => self.log(&format!("Warning: push to origin failed: {e}")).await,
        }
    }

    /// Whether this follow-up merges into its origin task's branch and that branch is on origin.
    async fn follow_up_into_origin_branch(&self) -> bool {
        let Some(id) = self.task.follow_up_of else {
            return false;
        };
        let Ok(origin) = self.ctx.store.get_task(id).await else {
            return false;
        };
        !origin.branch.is_empty()
            && origin.branch == self.target
            && exec::git::on_origin(&self.root, &self.target).await
    }

    /// Moves the target's ref to the task worktree's HEAD when that is a fast-forward and the ref
    /// has not moved since it was read. Returns the landed hash.
    async fn fast_forward_ref(&self) -> Result<String, String> {
        let old = exec::git::branch_head(&self.root, &self.target).await?;
        let new = exec::git::head(&self.worktree()).await?;
        if !exec::git::is_ancestor(&self.root, &old, &new).await? {
            return Err(format!(
                "fast-forward of {} not possible: {} is not an ancestor of {}",
                self.target, self.target, self.task.branch
            ));
        }
        exec::git::update_branch_ref(&self.root, &self.target, &new, &old).await?;
        Ok(new)
    }

    /// Whether the target is no longer an ancestor of the task branch: the base advanced since the
    /// last rebase. A failed check is logged and reads as no, so the failure counts.
    async fn base_moved_past(&self) -> bool {
        match exec::git::is_ancestor(&self.worktree(), &self.target, &self.task.branch).await {
            Ok(ancestor) => !ancestor,
            Err(e) => {
                (self.ctx.log)(&format!("Warning: task #{}: {e}", self.task.id));
                false
            }
        }
    }

    /// Rebases onto the target and verifies the new tip when the rebase moved it; `None` when it
    /// was not re-verified.
    async fn refresh_and_reverify(&self, cancel: &CancellationToken) -> Result<Option<Outcome>, String> {
        let before = exec::git::head(&self.worktree()).await;
        self.refresh_from_base(cancel).await?;
        let after = exec::git::head(&self.worktree()).await;
        if matches!((&before, &after), (Ok(a), Ok(b)) if a == b) {
            return Ok(None);
        }
        self.verify(cancel).await
    }

    /// Rebases the task branch onto the target, running the resolver for each commit that stops on
    /// conflicts. A failure never leaves the worktree mid-rebase.
    async fn refresh_from_base(&self, cancel: &CancellationToken) -> Result<(), String> {
        self.log(&format!("Rebasing branch onto {}...", self.target)).await;
        let result = self.rebase_resolving(cancel).await;
        if result.is_err()
            && let Err(e) = exec::git::abort_rebase(&self.worktree()).await
        {
            (self.ctx.log)(&format!("Warning: task #{}: {e}", self.task.id));
        }
        result
    }

    async fn rebase_resolving(&self, cancel: &CancellationToken) -> Result<(), String> {
        let wt = self.worktree();
        let mut step = exec::git::rebase_into(&wt, &self.target).await;
        while let Err(cause) = step {
            let files = exec::git::conflicted_files(&wt)
                .await
                .map_err(|e| format!("could not list conflicts: {e}"))?;
            if files.is_empty() {
                return Err(format!("rebase failed with no conflicted files: {cause}"));
            }
            (self.ctx.log)(&format!(
                "Task #{} has {} conflicted files during rebase, invoking resolver",
                self.task.id,
                files.len()
            ));
            self.log(&format!("Found {} conflicted files, invoking resolver...", files.len())).await;
            let marked = self.set_status_best_effort(Status::ResolvingConflicts).await;
            let resolver = crate::conflicts::Resolver {
                ctx: self.ctx,
                task: &self.task,
                cfg: self.cfg,
                workflow: self.workflow,
                root: &self.root,
                tlog: self.tlog,
                target: &self.target,
            };
            let resolved = resolver.resolve(&files, cancel).await;
            if marked {
                self.set_status_best_effort(Status::Finalizing).await;
            }
            resolved.map_err(|e| format!("rebase conflict resolution failed: {e}"))?;
            let remaining = exec::git::conflicted_files(&wt)
                .await
                .map_err(|e| format!("failed to verify conflict resolution: {e}"))?;
            if !remaining.is_empty() {
                return Err(format!(
                    "resolver left {} files still conflicted: [{}]",
                    remaining.len(),
                    remaining.join(" ")
                ));
            }
            (self.ctx.log)(&format!("Task #{} conflicts resolved, continuing rebase", self.task.id));
            self.log("Conflicts resolved, continuing rebase...").await;
            step = exec::git::continue_rebase(&wt).await;
        }
        Ok(())
    }

    /// Writes a phase status; a failure is only logged.
    async fn set_status_best_effort(&self, status: Status) -> bool {
        match self.ctx.store.set_status(self.task.id, status).await {
            Ok(_) => true,
            Err(e) => {
                (self.ctx.log)(&format!(
                    "Warning: failed to set {status} status for task #{}: {e}",
                    self.task.id
                ));
                false
            }
        }
    }

    /// The report of a fast-forwarded tip whose verify failed or passed
    /// only after failing; `None` otherwise.
    async fn verify_report(&self, merged_commit: String, outcome: Option<Outcome>) -> Option<Report> {
        let outcome = outcome.filter(|o| o.failed || o.attempts > 1)?;
        Some(Report {
            outcome,
            merged_commit,
            base_branch: self.target.clone(),
            parent_merge: merges_into_task_branch(&self.ctx.store, &self.task, &self.target).await,
        })
    }

    /// Runs `git.verify_command` in the task worktree, re-running a failed (not timed-out) run up
    /// to `git.verify_retries` more times. Without a command, or when skipped, there is no outcome.
    /// A final failure is an error unless `git.verify_on_failure` lets the merge proceed; an
    /// interruption always is.
    async fn verify(&self, cancel: &CancellationToken) -> Result<Option<Outcome>, String> {
        let command = self.git.verify_command.clone();
        if command.is_empty() {
            return Ok(None);
        }
        // `git.verify_parent_merges: false` skips merges into a parent task's branch.
        if !self.git.verify_parent_merges && merges_into_task_branch(&self.ctx.store, &self.task, &self.target).await {
            self.log(&format!(
                "Skipping verify command: {} is the branch of a parent task (git.verify_parent_merges: false)",
                self.target
            ))
            .await;
            return Ok(None);
        }
        let total = u32::try_from(self.git.verify_retries.max(0)).unwrap_or(u32::MAX).saturating_add(1);
        let suffix = |attempt: u32| {
            if total == 1 { String::new() } else { format!(" (attempt {attempt}/{total})") }
        };
        let (mut output, mut reason, mut log_path) = (String::new(), String::new(), String::new());
        let (mut failed_output, mut failed_log) = (String::new(), String::new());
        let mut attempts = 0;
        for attempt in 1..=total {
            attempts = attempt;
            self.log(&format!("Running verify command: {command}{}", suffix(attempt))).await;
            let gate = Gate {
                shell: "sh",
                command: command.clone(),
                cwd: self.worktree(),
                env: BTreeMap::new(),
                stdin: String::new(),
                timeout: self.git.verify_timeout,
                strip_claudecode: false,
            };
            let mut timed_out = false;
            (output, reason) = match shell::run(gate, cancel).await {
                Ok(GateEnd::Exited { code: 0, output }) => {
                    let output = verify::cap_output(output);
                    self.write_verify_log(attempt, total, &command, &output, "passed").await;
                    if attempt > 1 {
                        self.log(&format!("Verify command passed on attempt {attempt}/{total}")).await;
                    } else {
                        self.log("Verify command passed").await;
                    }
                    return Ok(Some(Outcome {
                        command,
                        failed: false,
                        reason,
                        attempts: attempt,
                        salient: verify::salient_lines(&failed_output),
                        log_path: failed_log,
                    }));
                }
                Ok(GateEnd::Cancelled) => {
                    self.write_verify_log(attempt, total, &command, "", "interrupted").await;
                    return Err("verify command interrupted: context canceled".to_owned());
                }
                Ok(GateEnd::Exited { code, output }) => (verify::cap_output(output), format!("exited with code {code}")),
                Ok(GateEnd::TimedOut { output }) => {
                    timed_out = true;
                    let limit = self.git.verify_timeout.map(domain::duration::format).unwrap_or_default();
                    (verify::cap_output(output), format!("timed out after {limit}"))
                }
                Err(e) => (String::new(), e),
            };
            log_path = self.write_verify_log(attempt, total, &command, &output, &reason).await;
            failed_output.clone_from(&output);
            failed_log.clone_from(&log_path);
            if timed_out || attempt == total {
                break;
            }
            self.log(&format!("Verify command {reason}{}; retrying on the same tip", suffix(attempt))).await;
            if !log_path.is_empty() {
                self.log(&format!("Full verify output: {log_path}")).await;
            }
        }
        let tail = verify::output_tail(&output, verify::LOG_TAIL_BYTES);
        if !tail.is_empty() {
            self.log(&format!("Verify command output (tail):\n{tail}")).await;
        }
        if !log_path.is_empty() {
            self.log(&format!("Full verify output: {log_path}")).await;
        }
        self.log(&format!("Verify command {reason}{}", verify::attempts_suffix(attempts))).await;
        if verify_report::non_blocking(&self.git.verify_on_failure) {
            self.log("Verify command failed; merging anyway (non-blocking verify)").await;
            return Ok(Some(Outcome {
                salient: verify::salient_lines(&output),
                command,
                failed: true,
                reason,
                attempts,
                log_path,
            }));
        }
        Err(format!(
            "verify command failed: {}",
            verify::failure_detail(&command, &reason, attempts, &output, &log_path)
        ))
    }

    /// Appends one run to `verify.log` beside the task log and returns its path, or empty when the
    /// write failed.
    async fn write_verify_log(&self, attempt: u32, total: u32, command: &str, output: &str, outcome: &str) -> String {
        let path = self.tlog.path.with_file_name("verify.log");
        let tip = exec::git::head(&self.worktree())
            .await
            .ok()
            .filter(|h| !h.is_empty())
            .map(|h| h.chars().take(12).collect::<String>())
            .unwrap_or_else(|| "unknown".to_owned());
        let block = verify::log_block(attempt, total, &verify::rfc3339_now(), &tip, command, output, outcome);
        match append(&path, &block).await {
            Ok(()) => path.to_string_lossy().into_owned(),
            Err(e) => {
                self.log(&format!("Warning: could not write verify log: {e}")).await;
                String::new()
            }
        }
    }

    /// Where the merge lands and why it cannot land yet, the first match winning: the main
    /// checkout when it is on the target branch; an idle task worktree with that branch checked
    /// out (a child landing on its parent's branch); any other git worktree holding it, unless it
    /// sits among the task worktrees; for the base branch or a missing one, nothing (the main
    /// checkout must switch); otherwise the branch's ref, which no checkout holds.
    async fn target_checkout(&self) -> Result<Readiness, String> {
        let branch = exec::git::current_branch(&self.root)
            .await
            .map_err(|e| format!("failed to check target branch: {e}"))?;
        let mut dir = self.root.clone();
        let mut what = "target checkout".to_owned();
        if branch != self.target {
            let blocked = |blocker: String| Readiness { landing: Landing::Ref, blocker, paths: Vec::new() };
            match target_worktree(&self.ctx.store, &self.task, &self.target).await {
                Some(wt) if !accepts_merges(wt.status) => {
                    return Ok(blocked(format!(
                        "{} is checked out in the worktree of task #{}, which is {}",
                        self.target, wt.task_id, wt.status
                    )));
                }
                Some(wt) => {
                    what = format!("target worktree of task #{}", wt.task_id);
                    dir = wt.path;
                }
                None => {
                    let holder = exec::git::worktree_with_branch(&self.root, &self.target)
                        .await
                        .map_err(|e| format!("failed to check target branch: {e}"))?;
                    match holder {
                        // A task worktree the task lookup missed (an isolated parallel branch,
                        // another project's task) may have an agent writing in it.
                        Some(path) if in_task_worktrees(&self.root, &path) => {
                            return Ok(blocked(format!(
                                "{} is checked out in task worktree {}",
                                self.target,
                                path.display()
                            )));
                        }
                        Some(path) => {
                            what = format!("worktree {}", path.display());
                            dir = path;
                        }
                        None if self.target == base_branch(self.cfg)
                            || !exec::git::branch_exists(&self.root, &self.target).await =>
                        {
                            return Ok(blocked(if branch == "HEAD" {
                                format!("main checkout is on a detached HEAD instead of {}", self.target)
                            } else {
                                format!("main checkout is on branch {branch} instead of {}", self.target)
                            }));
                        }
                        None => {
                            return Ok(Readiness { landing: Landing::Ref, blocker: String::new(), paths: Vec::new() });
                        }
                    }
                }
            }
        }
        let paths = exec::git::changed_paths(&dir, &self.cfg.merge_ignore_paths)
            .await
            .map_err(|e| format!("failed to check target branch: {e}"))?;
        let blocker = if paths.is_empty() { String::new() } else { blocked_detail(&what, &paths) };
        Ok(Readiness { landing: Landing::Checkout(dir), blocker, paths })
    }

    /// Waits until the target checkout is ready, sitting in `merge-blocked` with the reason as the
    /// error message meanwhile, then restores the status it had.
    async fn wait_ready(&self, cancel: &CancellationToken) -> Result<(), String> {
        let first = self.target_checkout().await?;
        if first.blocker.is_empty() {
            return Ok(());
        }
        self.ensure_target_exists().await?;
        let store = &self.ctx.store;
        let id = self.task.id;
        let prev = store.get_task(id).await.map(|t| t.status).unwrap_or(Status::Finalizing);
        let blocked_at = tokio::time::Instant::now();
        let mut blocker = first.blocker;
        (self.ctx.log)(&format!("Task #{id}: {blocker}, entering merge-blocked state"));
        self.log(&format!("Merge blocked: {blocker}")).await;
        self.write_status_detail(Status::MergeBlocked, blocker.clone()).await;
        crate::notify::merge_blocked(self.cfg, &self.ctx.log, &self.project, &self.task, &blocker, &first.paths)
            .await;
        let timeout = self.cfg.merge_clean_target_timeout;
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Err("context canceled".to_owned()),
                () = tokio::time::sleep(BLOCKED_RECHECK) => {}
            }
            let latest = match self.target_checkout().await {
                Ok(r) => r.blocker,
                Err(e) => {
                    (self.ctx.log)(&format!("Task #{id}: {e}"));
                    continue;
                }
            };
            if latest.is_empty() {
                (self.ctx.log)(&format!(
                    "Task #{id}: target checkout is clean and on {}, proceeding with merge",
                    self.target
                ));
                self.write_status_detail(prev, String::new()).await;
                return Ok(());
            }
            self.ensure_target_exists().await?;
            if !timeout.is_zero() && blocked_at.elapsed() >= timeout {
                return Err(format!(
                    "target checkout still dirty after {}: {latest}",
                    domain::duration::format(timeout)
                ));
            }
            if latest != blocker {
                blocker = latest;
                self.log(&format!("Merge blocked: {blocker}")).await;
                self.write_status_detail(Status::MergeBlocked, blocker.clone()).await;
            }
        }
    }

    /// Fails a blocked merge at once when its target branch is gone: no wait can bring it back.
    async fn ensure_target_exists(&self) -> Result<(), String> {
        if exec::git::branch_exists(&self.root, &self.target).await {
            Ok(())
        } else {
            Err(format!("target branch {} does not exist", self.target))
        }
    }

    /// Writes a status with its detail; a failure is only logged and never interrupts the wait.
    async fn write_status_detail(&self, status: Status, detail: String) {
        if let Err(e) = self.ctx.store.set_status_detail(self.task.id, status, detail).await {
            (self.ctx.log)(&format!(
                "Warning: failed to set {status} status for task #{}: {e}",
                self.task.id
            ));
        }
    }

    /// Recreates a worktree whose directory is gone from the kept task branch, so a retried merge
    /// lands the work on it. A failure is only logged; the merge then fails on it.
    async fn restore_worktree(&self) {
        let task = &self.task;
        if !task.worktree || task.worktree_path.is_empty() || task.branch.is_empty() {
            return;
        }
        let path = self.worktree();
        if tokio::fs::try_exists(&path).await.unwrap_or(true) || !exec::git::branch_exists(&self.root, &task.branch).await {
            return;
        }
        self.log(&format!(
            "Worktree {} no longer exists; recreating it from branch {}",
            task.worktree_path, task.branch
        ))
        .await;
        if let Err(e) = exec::git::ensure_worktree_at(&self.root, &path, &task.branch, &self.target).await {
            self.log(&format!("Warning: failed to recreate worktree: {e}")).await;
        }
    }

    /// Removes the worktree and branch after a merge.
    async fn cleanup(&self) {
        self.log("Cleaning up worktree and branch...").await;
        let warn = |e: String| (self.ctx.log)(&format!("Warning: cleanup for task #{}: {e}", self.task.id));
        crate::parallel::remove_task_isolated_branches(&self.ctx.store, &self.root, &self.task, &*self.ctx.log).await;
        if let Err(e) = exec::git::remove_worktree(&self.root, &self.worktree()).await {
            warn(e);
        }
        if self.task.checkout_branch.is_empty()
            && let Err(e) = exec::git::delete_branch(&self.root, &self.task.branch).await
        {
            warn(e);
        }
        if let Err(e) = self.ctx.store.set_worktree_path(self.task.id, String::new()).await {
            warn(e.to_string());
        }
        self.log("Cleanup completed").await;
    }
}

/// `<checkout> has uncommitted changes: <entries>`, naming at most [`MAX_BLOCKING_PATHS_SHOWN`]
/// entries.
fn blocked_detail(checkout: &str, paths: &[String]) -> String {
    let shown = paths.iter().take(MAX_BLOCKING_PATHS_SHOWN).cloned().collect::<Vec<_>>().join(", ");
    let more = paths.len().saturating_sub(MAX_BLOCKING_PATHS_SHOWN);
    if more == 0 {
        format!("{checkout} has uncommitted changes: {shown}")
    } else {
        format!("{checkout} has uncommitted changes: {shown}, and {more} more")
    }
}

/// Appends `text` to the file, creating it and its directory.
async fn append(path: &Path, text: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let mut file = tokio::fs::OpenOptions::new().create(true).append(true).open(path).await?;
    file.write_all(text.as_bytes()).await
}

/// The digest of a step that ran more than one pass, for the default final summary prompt; empty
/// for a single pass.
fn pass_digest(name: &str, records: &[store::StepPass]) -> String {
    if records.len() < 2 {
        return String::new();
    }
    let mut out = format!("Passes of {name} ({}):\n", records.len());
    for r in records {
        out.push_str(&format!("- pass {}: {}", r.pass, r.status));
        if let Some(gate) = &r.exit_gate {
            out.push_str(&format!(", exit gate {}", gate.verdict));
        }
        let first = r.context.lines().next().unwrap_or_default();
        if !first.is_empty() {
            out.push_str(": ");
            out.extend(first.chars().take(120));
        }
        out.push('\n');
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod digest_tests {
    use super::*;

    fn pass(n: i64, verdict: Option<&str>, context: &str) -> store::StepPass {
        store::StepPass {
            pass: n,
            status: "completed".to_owned(),
            started_at: None,
            completed_at: None,
            context: context.to_owned(),
            exit_gate: verdict.map(|v| store::ExitGate { verdict: v.to_owned(), condition: None, output_tail: None }),
        }
    }

    #[test]
    fn digest_lists_passes_of_a_looped_step() {
        assert_eq!(pass_digest("a", &[pass(1, None, "x")]), "");
        let long = "y".repeat(130);
        let got = pass_digest("c", &[pass(1, Some("continue"), "one\ntwo"), pass(2, Some("exit"), ""), pass(3, None, &long)]);
        let want = format!(
            "Passes of c (3):\n- pass 1: completed, exit gate continue: one\n- pass 2: completed, exit gate exit\n- pass 3: completed: {}\n\n",
            "y".repeat(120)
        );
        assert_eq!(got, want);
    }
}
