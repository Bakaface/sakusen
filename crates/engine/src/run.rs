//! One run of a task: workspace preparation, its steps in order from the cursor, then finalization.
//!
//! Supported: sequential headless agent steps, shared parallel groups, loops on
//! step context or an exit command, the human approval pause and the tmux
//! step pause, isolated groups and fanout steps. Step references fail the
//! run with an explicit "not supported by this build yet" error.

use crate::prompt::{self, Vars};
use crate::tasklog::{TaskLog, stamp};
use crate::DaemonLog;
use crate::failure::{self, Class};
use config::{Config, ExitCondition, LoopSpec, Step, StepKind, Workflow};
use domain::duration;
use domain::text::quote;
use domain::instance::{self, Env};
use domain::task::{Status, worktree_dir_name};
use exec::headless::{self, Event, Outcome, Spawn};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use store::{Store, Task};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// A step's timeout when it sets none or an unparseable one.
const DEFAULT_STEP_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Log lines kept in a failed step's error.
const ERROR_TAIL_LINES: usize = 20;

/// What a run hands back to the scheduler.
#[derive(Clone)]
pub struct RunContext {
    pub store: Store,
    pub env: Env,
    pub log: DaemonLog,
    /// Creates fanout children through the daemon's create path.
    pub spawner: crate::Spawner,
    /// The live output of running tasks.
    pub live: crate::live::Live,
    /// Worker slots shared with isolated branches.
    pub slots: crate::slots::Slots,
    /// Creates or reuses verify fix tasks through the daemon's create path.
    pub verify_fix: crate::VerifyFixHost,
}

/// How a run ended without an error.
enum End {
    /// Finalized or paused at a gate.
    Done,
    /// Cancelled by shutdown; the task resumes at the same step.
    Interrupted,
}

fn step_failed(step: &str, cause: &str) -> String {
    format!("step {} failed: {cause}", quote(step))
}

pub(crate) fn not_supported(what: &str) -> String {
    format!("{what} are not supported by this build yet")
}

/// The error of a task whose run was stopped (the text is unpinned).
pub const STOPPED: &str = "task stopped";

/// How a run ended. The scheduler records it, because only it knows
/// whether the run was stopped and why.
#[derive(Debug)]
pub enum RunEnd {
    /// Finalized or paused; everything is already written.
    Done,
    /// Cancelled before it ended.
    Interrupted,
    /// Failed with the task's error message.
    Failed(String),
}

/// Runs a claimed task to its end, a pause or an interruption.
pub async fn run_task(ctx: RunContext, id: i64, cancel: CancellationToken) -> RunEnd {
    ctx.live.begin(id).await;
    let outcome = run(&ctx, id, &cancel).await;
    ctx.live.end(id).await;
    match outcome {
        Ok(End::Done) => RunEnd::Done,
        Ok(End::Interrupted) => RunEnd::Interrupted,
        // A failure caused by the cancellation is an interruption.
        Err(_) if cancel.is_cancelled() => RunEnd::Interrupted,
        Err(message) => crate::retry::after_failure(&ctx, id, message).await,
    }
}

pub(crate) async fn load_config(env: &Env, root: &Path) -> Result<Config, String> {
    let env = env.clone();
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || config::load_for_run(&env, &root))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("failed to load config: {e}"))
}

/// The workflow the task runs: its stored snapshot, else a live lookup.
pub(crate) async fn task_workflow(store: &Store, task: &Task, cfg: &Config) -> Result<Workflow, String> {
    if let Some(version) = task.workflow_version {
        let text = store.workflow_version(version).await.map_err(|e| e.to_string())?;
        return Workflow::from_snapshot(&text);
    }
    cfg.workflow(&task.workflow).ok_or_else(|| {
        format!(
            "workflow {} is not available for this project (check the `workflows:` list in .sakusen.yml)",
            quote(&task.workflow)
        )
    })
}

use crate::finalize::target_branch as base_branch;

/// The base a new worktree branches from. This is the one place a follow-up's branch base is
/// decided: an explicit or pinned `target_branch` wins. Otherwise the follow-up builds on where its
/// origin's work is: the origin's branch while it is unmerged, else the branch the origin landed on
/// if that still exists, else the normal base. A base other than the normal one is persisted as the
/// follow-up's target branch.
async fn follow_up_base(ctx: &RunContext, task: &Task, cfg: &Config, root: &Path) -> Result<String, String> {
    let normal = base_branch(task, cfg);
    let Some(origin_id) = task.follow_up_of else {
        return Ok(normal);
    };
    if !task.target_branch.is_empty() {
        return Ok(normal);
    }
    let Ok(origin) = ctx.store.get_task(origin_id).await else {
        return Ok(normal);
    };
    let landed = base_branch(&origin, cfg);
    // Merge cleanup deletes a merged branch, so an existing one is unmerged unless its target
    // already contains it; an undecidable check counts as unmerged.
    let unmerged = !origin.branch.is_empty()
        && exec::git::branch_exists(root, &origin.branch).await
        && exec::git::is_ancestor(root, &origin.branch, &landed).await != Ok(true);
    let (base, why) = if unmerged {
        (origin.branch, "is not merged")
    } else if landed != normal && exec::git::branch_exists(root, &landed).await {
        (landed, "landed there")
    } else {
        return Ok(normal);
    };
    ctx.store
        .set_target_branch(task.id, base.clone())
        .await
        .map_err(|e| e.to_string())?;
    (ctx.log)(&format!(
        "Task #{} follows up task #{origin_id}, whose work {why}; using {base} as the target branch",
        task.id
    ));
    Ok(base)
}

/// Ensures the task's checkout and returns its root and whether a worktree was created now.
pub(crate) async fn prepare_workspace(
    ctx: &RunContext,
    task: &Task,
    cfg: &Config,
    root: &Path,
) -> Result<(PathBuf, bool), String> {
    let store = &ctx.store;
    let mut created = false;
    let checkout = if task.worktree {
        let mut branch = task.branch.clone();
        if !task.checkout_branch.is_empty() {
            // The checkout path never claims: the branch is the checked-out one, persisted before
            // the worktree is added.
            if branch.is_empty() {
                branch = task.checkout_branch.clone();
            }
            store.set_branch(task.id, branch.clone()).await.map_err(|e| e.to_string())?;
        }
        // A revived task never adopts names a live task now holds.
        let taken = !branch.is_empty()
            && task.checkout_branch.is_empty()
            && store.identity_held(task.id).await.map_err(|e| e.to_string())?;
        if branch.is_empty() || taken {
            branch = store
                .claim_identity(task.id, cfg.branch_template.clone())
                .await
                .map_err(|e| e.to_string())?
                .branch;
        }
        if branch.is_empty() {
            branch = instance::fallback_branch_name(task.id);
            store.set_branch(task.id, branch.clone()).await.map_err(|e| e.to_string())?;
        }
        let path = instance::repo_worktrees_dir(root).join(worktree_dir_name(&branch));
        // A provisioned worktree is reused as it is.
        let reuse = !task.worktree_path.is_empty() && path.join(".git").exists();
        if !reuse {
            // Provisioning force-removes the path, so a live worktree of another active task stops
            // it instead.
            if path.exists() {
                let owner = store
                    .worktree_owner(task.id, path.to_string_lossy().into_owned())
                    .await
                    .map_err(|e| e.to_string())?;
                if let Some(owner) = owner {
                    return Err(format!(
                        "failed to create worktree: {} is in use by active task #{owner}",
                        path.display()
                    ));
                }
            }
            if task.checkout_branch.is_empty() {
                let base = follow_up_base(ctx, task, cfg, root).await?;
                exec::git::create_worktree(root, &path, &branch, &base)
                    .await
                    .map_err(|e| {
                        if e.starts_with("failed to create worktree") {
                            e
                        } else {
                            format!("failed to create worktree: {e}")
                        }
                    })?;
            } else {
                exec::git::checkout_worktree(root, &path, &task.checkout_branch)
                    .await
                    .map_err(|e| format!("failed to checkout worktree: {e}"))?;
            }
            created = true;
        }
        path
    } else {
        root.to_path_buf()
    };
    store
        .set_worktree_path(task.id, checkout.to_string_lossy().into_owned())
        .await
        .map_err(|e| e.to_string())?;
    // The worktree's `.sakusen`, without a `logs` directory.
    tokio::fs::create_dir_all(checkout.join(instance::PROJECT_DIR))
        .await
        .map_err(|e| format!("failed to create sakusen dirs: {e}"))?;
    Ok((checkout, created))
}

/// Fills a worktree an interactive session re-created: sync paths and setup commands as a run of
/// `workflow` would; a failure is only logged.
pub(crate) async fn populate_recreated(ctx: &RunContext, cfg: &Config, workflow: &Workflow, root: &Path, checkout: &Path) {
    let sync = cfg.worktree_sync(workflow);
    if !sync.is_empty()
        && let Err(e) =
            exec::worktree_sync::sync_paths(root.to_path_buf(), checkout.to_path_buf(), sync.copy, sync.link).await
    {
        (ctx.log)(&format!("Warning: failed to sync paths to worktree: {e}"));
    }
    let (single, list) = cfg.worktree_setup(workflow);
    let never = CancellationToken::new();
    if let Err(e) = crate::setup::run(&ctx.log, root, checkout, &single, &list, &never).await {
        (ctx.log)(&format!("Warning: {e}"));
    }
}

/// Fills a prepared checkout before any step: sync paths and setup commands in worktree mode, its
/// `.sakusen` and the attached images. Returns the images' prompt paths, or `None` when cancelled.
/// Isolated branch worktrees are filled the same way.
pub(crate) async fn populate(
    ctx: &RunContext,
    cfg: &Config,
    workflow: &Workflow,
    root: &Path,
    checkout: &Path,
    task: &Task,
    cancel: &CancellationToken,
) -> Result<Option<Vec<String>>, String> {
    if task.worktree {
        let sync = cfg.worktree_sync(workflow);
        if !sync.is_empty()
            && let Err(e) =
                exec::worktree_sync::sync_paths(root.to_path_buf(), checkout.to_path_buf(), sync.copy, sync.link).await
        {
            (ctx.log)(&format!("Warning: failed to sync paths to worktree: {e}"));
        }
        let (single, list) = cfg.worktree_setup(workflow);
        if crate::setup::run(&ctx.log, root, checkout, &single, &list, cancel).await?.is_none() {
            return Ok(None);
        }
    }
    tokio::fs::create_dir_all(checkout.join(instance::PROJECT_DIR))
        .await
        .map_err(|e| format!("failed to create sakusen dirs: {e}"))?;
    // A failed copy drops every image from the prompts.
    let images = crate::images::copy_into(checkout, &task.workdir, &task.images)
        .await
        .unwrap_or_else(|e| {
            (ctx.log)(&format!("Warning: failed to copy images to worktree: {e}"));
            Vec::new()
        });
    Ok(Some(images))
}

async fn run(ctx: &RunContext, id: i64, cancel: &CancellationToken) -> Result<End, String> {
    let store = &ctx.store;
    let task = store.get_task(id).await.map_err(|e| e.to_string())?;
    // The class describes only this attempt; step_attempts carries over.
    if !task.last_failure_class.is_empty() {
        store.set_failure_class(id, String::new()).await.map_err(|e| e.to_string())?;
    }
    let project = store.get_project(task.project_id).await.map_err(|e| e.to_string())?;
    let root = PathBuf::from(&project.path);
    let tlog = TaskLog {
        path: instance::repo_logs_dir(&root).join(id.to_string()).join("task.log"),
    };
    let cfg = load_config(&ctx.env, &root).await?;
    let mut workflow = task_workflow(store, &task, &cfg).await?;
    // A task running its own definition follows edits at step boundaries.
    let mut dynamic = (task.workflow == store::dynamic_name(id))
        .then_some(task.workflow_version)
        .flatten();
    // A task's own definition is copied beside its logs, best effort.
    if let Ok(Some(yaml)) = store.dynamic_workflow(id).await {
        let dir = instance::repo_logs_dir(&root).join(id.to_string());
        if tokio::fs::create_dir_all(&dir).await.is_ok() {
            let _written = tokio::fs::write(dir.join("workflow.yml"), yaml).await;
        }
    }
    // A merge retry, or a run restarted by recovery mid-finalization, re-runs only finalization: no
    // step runs, and the kept worktree is used as it is.
    if matches!(
        task.status,
        Status::Finalizing | Status::Summarizing | Status::MergeBlocked | Status::ResolvingConflicts
    ) {
        crate::finalize::finalize(ctx, id, &workflow, &cfg, &root, &tlog, cancel).await?;
        return Ok(End::Done);
    }
    let (checkout, _) = prepare_workspace(ctx, &task, &cfg, &root).await?;
    let Some(images) = populate(ctx, &cfg, &workflow, &root, &checkout, &task, cancel).await? else {
        return Ok(End::Interrupted);
    };
    // An interrupted step's leftovers are committed before it runs again.
    crate::checkpoint::Checkpoint { ctx, cfg: &cfg, task: &task, checkout: &checkout, tlog: &tlog }
        .interrupted(&workflow)
        .await;

    let mut index = usize::try_from(task.step_index).unwrap_or(0);
    // A run resuming past an interactive step captures that step's chat summary first, before the
    // next step or finalization.
    if let Some(prev_index) = index.checked_sub(1)
        && let Some(prev) = workflow.steps.get(prev_index)
        && cfg.step_is_tmux(&workflow, prev)
    {
        let task = store.get_task(id).await.map_err(|e| e.to_string())?;
        let step_run = StepRun {
            ctx,
            task: &task,
            cfg: &cfg,
            workflow: &workflow,
            step: prev,
            index: prev_index,
            checkout: &checkout,
            root: &root,
            tlog: &tlog,
            project_name: &project.name,
            images: &images,
        };
        let vars = step_run.vars().await;
        let paused = crate::capture::Paused { ctx, cfg: &cfg, workflow: &workflow, root: &root, vars: &vars };
        if let Err(e) = paused.capture(&task, cancel).await {
            (ctx.log)(&format!("Blocking task #{id}: {e}"));
            // With no step left the capture was finalization's first act, and its failure is
            // recorded in the task log.
            if index >= workflow.steps.len()
                && let Err(werr) = tlog.line(&format!("Error: blocking finalization — {e}")).await
            {
                (ctx.log)(&format!("Warning: failed to write task log for task #{id}: {werr}"));
            }
            return Err(e);
        }
    }
    // Only a run whose agent work reached the end reports a completion; finishing a paused task
    // with no step left does not.
    let mut ran_step = false;
    loop {
        if let Some(version) = dynamic.as_mut()
            && let Some(edited) = enter_dynamic_step(ctx, &cfg, id, index, version, &workflow).await?
        {
            workflow = edited;
        }
        let Some(step) = workflow.steps.get(index) else { break };
        if cancel.is_cancelled() {
            return Ok(End::Interrupted);
        }
        ran_step = true;
        if let Some(what) = step.kind.unsupported() {
            return Err(step_failed(&step.name, &not_supported(what)));
        }
        let cursor = i64::try_from(index).unwrap_or(i64::MAX);
        // A fanout re-entered with its record still running is a resume.
        let fanout_resume = step.kind == StepKind::Fanout
            && store
                .step_rows(id)
                .await
                .map_err(|e| e.to_string())?
                .get(&step.name)
                .is_some_and(|r| r.status == "running");
        store.set_cursor(id, cursor, step.name.clone()).await.map_err(|e| e.to_string())?;
        store.start_step(id, step.name.clone()).await.map_err(|e| e.to_string())?;
        // A source's earlier list never reaches a re-run.
        if workflow.is_fanout_source(&step.name) {
            store
                .clear_published_items(id, step.name.clone())
                .await
                .map_err(|e| e.to_string())?;
        }
        // Re-read so prompts see the cursor, branch and fields as stored.
        let task = store.get_task(id).await.map_err(|e| e.to_string())?;
        let step_run = StepRun {
            ctx,
            task: &task,
            cfg: &cfg,
            workflow: &workflow,
            step,
            index,
            checkout: &checkout,
            root: &root,
            tlog: &tlog,
            project_name: &project.name,
            images: &images,
        };
        let tmux = step.kind != StepKind::Fanout && cfg.step_is_tmux(&workflow, step);
        if step.kind == StepKind::Fanout {
            match crate::fanout::run_step(&step_run, !fanout_resume).await? {
                crate::fanout::Outcome::Suspended => return Ok(End::Done),
                crate::fanout::Outcome::Done(aggregate) => store
                    .complete_step(id, step.name.clone(), Some(aggregate))
                    .await
                    .map_err(|e| e.to_string())?,
            }
        } else if step.kind == StepKind::Parallel {
            // The group's record holds the engine-built aggregate verbatim.
            let Some(aggregate) = crate::parallel::run_group(&step_run, cancel).await? else {
                return Ok(End::Interrupted);
            };
            store
                .complete_step(id, step.name.clone(), Some(aggregate))
                .await
                .map_err(|e| e.to_string())?;
        } else if tmux {
            // The record is completed at spawn so the task can pause; its context is captured when
            // the task moves on.
            step_run.run_tmux().await?;
            step_run.capture(String::new(), true, cancel).await?;
        } else {
            let Some(result) = step_run.run(cancel).await? else {
                return Ok(End::Interrupted);
            };
            step_run.capture(result, false, cancel).await?;
            // A tmux source can still publish; its fanout checks then.
            crate::fanout::check_source(&step_run).await?;
        }
        // A step that succeeds ends its retries and forgets its idle output.
        let _removed = tokio::fs::remove_file(
            tlog.path.parent().unwrap_or(&root).join(format!("idle-{}.txt", step.name)),
        )
        .await;
        if task.step_attempts > 0
            || task.timeout_attempts > 0
            || !task.last_failure_class.is_empty()
            || !task.error_message.is_empty()
        {
            store.reset_step_attempts(id).await.map_err(|e| e.to_string())?;
        }
        let checkpoint = crate::checkpoint::Checkpoint { ctx, cfg: &cfg, task: &task, checkout: &checkout, tlog: &tlog };
        if step.human || tmux {
            // A human step's work is committed before the pause.
            checkpoint.step(&step.name, tmux).await;
            // The cursor moves past a pausing step; a tmux session pauses at `tmux` even on a human
            // step.
            store
                .set_cursor(id, cursor.saturating_add(1), String::new())
                .await
                .map_err(|e| e.to_string())?;
            let pause = if tmux { Status::Tmux } else { Status::AwaitingApproval };
            store.set_status(id, pause).await.map_err(|e| e.to_string())?;
            // The run paused itself, so the event is genuine.
            crate::notify::waiting_for_input(ctx, &cfg, &task).await;
            return Ok(End::Done);
        }
        index = match &step.loop_spec {
            Some(spec) => step_run.after_loop(spec, cancel).await?,
            None => index.saturating_add(1),
        };
        // After loop evaluation, so an exit command sees the pass's changes uncommitted.
        checkpoint.step(&step.name, tmux).await;
    }
    let task = store.get_task(id).await.map_err(|e| e.to_string())?;
    if !crate::finalize::fast_track(ctx, &task, &root).await? {
        crate::finalize::finalize(ctx, id, &workflow, &cfg, &root, &tlog, cancel).await?;
    }
    // A run cut short by shutdown sends nothing; a finalization that ends anywhere but `completed`
    // is not reported as a completion but as a failure.
    let task = store.get_task(id).await.map_err(|e| e.to_string())?;
    if ran_step && !cancel.is_cancelled() {
        match task.status {
            Status::Completed => crate::notify::completed(ctx, &cfg, &task).await,
            Status::MergeFailed | Status::Failed => crate::notify::failed(ctx, Some(&cfg), &task).await,
            _ => {}
        }
    }
    Ok(End::Done)
}

/// How often an edit may land between reading a task's definition and
/// moving its cursor before the run gives up.
const MAX_DYNAMIC_ENTER_ATTEMPTS: usize = 5;

/// Moves a dynamic task's cursor to step `index` of its latest definition, or past its last step,
/// so an edit racing the move is either seen here or rejected. Returns the edited definition when
/// it changed since `version`, which is updated.
async fn enter_dynamic_step(
    ctx: &RunContext,
    cfg: &Config,
    id: i64,
    index: usize,
    version: &mut i64,
    current: &Workflow,
) -> Result<Option<Workflow>, String> {
    let store = &ctx.store;
    let mut edited: Option<Workflow> = None;
    for _ in 0..MAX_DYNAMIC_ENTER_ATTEMPTS {
        let task = store.get_task(id).await.map_err(|e| e.to_string())?;
        if let Some(stored) = task.workflow_version
            && stored != *version
        {
            let next = task_workflow(store, &task, cfg)
                .await
                .map_err(|e| format!("failed to reload dynamic workflow of task #{id}: {e}"))?;
            (ctx.log)(&format!("Task #{id}: workflow edited, continuing with the new definition"));
            *version = stored;
            edited = Some(next);
        }
        let wf = edited.as_ref().unwrap_or(current);
        let name = wf.steps.get(index).map(|s| s.name.clone()).unwrap_or_default();
        let cursor = i64::try_from(index).unwrap_or(i64::MAX);
        if store
            .enter_dynamic_step(id, cursor, name, *version)
            .await
            .map_err(|e| format!("failed to update task step: {e}"))?
        {
            return Ok(edited);
        }
    }
    Err(format!("task #{id}: workflow kept changing while entering step {index}"))
}

/// Classifies a failed headless step from its output.
fn classify_step(code: i32, tail: &str, result: &str, raw: Option<&failure::RawResult>) -> failure::Failure {
    let text = match raw {
        Some(r) if result.is_empty() => r.result.as_str(),
        _ => result,
    };
    failure::classify(
        &failure::Input { exit_code: code, log_tail: tail, result_text: text, raw },
        jiff::Timestamp::now(),
    )
}

/// A step's timeout: its own when it parses to a positive duration, else the default.
pub(crate) fn step_timeout(text: &str) -> Duration {
    duration::parse(text)
        .ok()
        .and_then(|d| d.positive())
        .unwrap_or(DEFAULT_STEP_TIMEOUT)
}

/// What one headless spawn runs.
#[derive(Clone)]
pub(crate) struct Spawned<'s> {
    /// The step or branch name: `SAKUSEN_STEP` and the file names.
    pub name: &'s str,
    pub agent_ref: String,
    pub agent: config::Agent,
    pub prompt_text: String,
    pub timeout: Duration,
    /// Zero disables the idle watchdog.
    pub idle_timeout: Duration,
    /// Where the region and the streamed output go.
    pub log: &'s TaskLog,
    pub raw_output: PathBuf,
    /// The recorded headless session, exported as `SAKUSEN_SESSION_ID`.
    pub session_id: Option<String>,
    /// `SAKUSEN_PURPOSE`: `step`, or `merge_conflict` for the resolver.
    pub purpose: &'static str,
}

/// How a spawn ended.
pub(crate) enum SpawnEnd {
    Exited { code: i32, region: u64, result: String },
    TimedOut(Duration),
    IdleTimedOut { idle: Duration, region: u64 },
    Cancelled,
}

/// One headless agent step.
pub(crate) struct StepRun<'a> {
    pub(crate) ctx: &'a RunContext,
    pub(crate) task: &'a Task,
    pub(crate) cfg: &'a Config,
    pub(crate) workflow: &'a Workflow,
    pub(crate) step: &'a Step,
    /// The step's position among the top-level steps.
    pub(crate) index: usize,
    pub(crate) checkout: &'a Path,
    pub(crate) root: &'a Path,
    pub(crate) tlog: &'a TaskLog,
    /// The project's name, for tmux session names.
    pub(crate) project_name: &'a str,
    /// The copied images, relative to the agent's start directory.
    pub(crate) images: &'a [String],
}

impl StepRun<'_> {
    pub(crate) fn fail(&self, cause: &str) -> String {
        step_failed(&self.step.name, cause)
    }

    /// The prompt's placeholder values.
    pub(crate) async fn vars(&self) -> Vars {
        let t = self.task;
        let mut v = Vars::default();
        // The task's own input and context expand their task references once, before they are
        // inlined.
        self.fetch_task_refs(&mut v, &t.input).await;
        self.fetch_task_refs(&mut v, &t.context).await;
        v.set("task.id", t.id.to_string());
        v.set("task.title", t.title.clone());
        v.set("task.input", prompt::render_task_refs(&t.input, &v));
        v.set("task.context", prompt::render_task_refs(&t.context, &v));
        v.set("task.slug", t.slug.clone());
        v.set("task.branch", t.branch.clone());
        v.set("task.images", self.images.join("\n"));
        self.set_follow_up_vars(&mut v).await;
        v.set("git.base_branch", self.cfg.base_branch.clone());
        v.set("git.target_branch", base_branch(t, self.cfg));
        v.set("git.repo_root", self.root.to_string_lossy());
        // Outside a loop range both render 0.
        let (iteration, max) = self
            .enclosing_loop()
            .map_or((0, 0), |spec| (t.loop_iteration, spec.max_iterations));
        v.set("loop.iteration", iteration.to_string());
        v.set("loop.max_iterations", max.to_string());
        v.set("now", jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S%:z").to_string());
        crate::finalize::set_vars(&mut v, &self.ctx.store, t, self.workflow, self.cfg).await;
        crate::parallel::set_branch_vars(&mut v, self.workflow, t);
        match self.ctx.store.step_contexts(t.id).await {
            Ok(contexts) => {
                for (name, context) in contexts {
                    v.set_step(&name, context);
                }
            }
            Err(e) => (self.ctx.log)(&format!(
                "Warning: failed to read step contexts for task #{}: {e}",
                t.id
            )),
        }
        v
    }

    /// The `follow_up.*` placeholders, read from the origin at each launch; a non-follow-up or an
    /// unreadable origin leaves them empty.
    async fn set_follow_up_vars(&self, v: &mut Vars) {
        let Some(id) = self.task.follow_up_of else {
            return;
        };
        match self.ctx.store.get_task(id).await {
            Ok(o) => {
                v.set("follow_up.id", id.to_string());
                v.set("follow_up.title", o.title);
                v.set("follow_up.input", o.input);
                v.set("follow_up.context", o.context);
                v.set("follow_up.branch", o.branch);
                v.set("follow_up.status", o.status.as_str());
            }
            Err(e) => (self.ctx.log)(&format!("template: failed to resolve follow_up: {e}")),
        }
    }

    /// Fetches every task `text` references with `{{tasks.<id>.<field>}}`; a task that cannot be
    /// read renders empty and is logged.
    pub(crate) async fn fetch_task_refs(&self, v: &mut Vars, text: &str) {
        for r in domain::task::extract_task_refs(text) {
            match self.ctx.store.get_task(r.id).await {
                Ok(t) => v.set_task(
                    r.id,
                    prompt::TaskFields { title: t.title, branch: t.branch, input: t.input, context: t.context },
                ),
                Err(e) => (self.ctx.log)(&format!("template: failed to resolve {}: {e}", r.raw)),
            }
        }
    }

    /// Renders a step's prompt. The stored prompt has its includes expanded at creation; its
    /// source's includes must still resolve at launch, and includes left in a definition stored
    /// without expansion are read now. The error is `prompt: <cause>`.
    pub(crate) async fn render_prompt(&self, step: &Step, vars: &mut Vars) -> Result<String, String> {
        let check = if step.prompt_source.is_empty() { &step.prompt } else { &step.prompt_source };
        let text = if config::prompts::has_include(check) {
            let (source, dirs) = (check.clone(), self.cfg.prompt_dirs.clone());
            let expanded = tokio::task::spawn_blocking(move || config::prompts::expand_includes(&source, &dirs))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .map_err(|e| format!("prompt: {e}"))?;
            if step.prompt_source.is_empty() { expanded } else { step.prompt.clone() }
        } else {
            step.prompt.clone()
        };
        self.set_track_vars(vars).await?;
        self.fetch_task_refs(vars, &text).await;
        Ok(crate::images::append_section(prompt::render(&text, vars), self.images))
    }

    /// The track placeholders, from the chain read afresh at each launch so track updates made
    /// during the run reach later steps. A trackless task leaves them empty; a chain that cannot be
    /// read fails the step.
    pub(crate) async fn set_track_vars(&self, vars: &mut Vars) -> Result<(), String> {
        let Some(id) = self.task.track_id else {
            return Ok(());
        };
        let chain = self
            .ctx
            .store
            .track_chain(id)
            .await
            .map_err(|e| format!("failed to load track chain for track {id}: {e}"))?;
        let Some(leaf) = chain.last() else {
            return Ok(());
        };
        vars.set("track.id", leaf.id.to_string());
        vars.set("track.name", leaf.name.clone());
        vars.set("track.own_context", leaf.context.clone());
        vars.set("track.context", prompt::format_track_chain(chain.iter().map(|t| (t.name.as_str(), t.context.as_str()))));
        Ok(())
    }

    /// The contract variables every spawn of step `name` gets, without the agent and its files.
    pub(crate) fn contract_env(&self, name: &str) -> BTreeMap<String, String> {
        let t = self.task;
        let mut env = BTreeMap::new();
        let mut set = |k: &str, v: String| {
            env.insert(k.to_owned(), v);
        };
        set("SAKUSEN_TASK_ID", t.id.to_string());
        set("SAKUSEN_STEP", name.to_owned());
        set("SAKUSEN_WORKTREE", self.checkout.to_string_lossy().into_owned());
        set("SAKUSEN_PROJECT_PATH", self.root.to_string_lossy().into_owned());
        set("SAKUSEN_PURPOSE", "step".to_owned());
        if let Some(track) = t.track_id {
            set("SAKUSEN_TRACK_ID", track.to_string());
        }
        env
    }

    /// The environment of a step spawn: the agent's `env:`, then the contract variables, which win.
    fn env(&self, name: &str, agent_ref: &str, agent_env: &BTreeMap<String, String>, prompt_file: &Path, result_file: &Path) -> BTreeMap<String, String> {
        let mut env = agent_env.clone();
        env.extend(self.contract_env(name));
        env.insert("SAKUSEN_AGENT".to_owned(), agent_ref.to_owned());
        env.insert("SAKUSEN_PROMPT_FILE".to_owned(), prompt_file.to_string_lossy().into_owned());
        env.insert("SAKUSEN_RESULT_FILE".to_owned(), result_file.to_string_lossy().into_owned());
        env
    }

    /// The agent's start directory.
    pub(crate) async fn start_dir(&self) -> Result<PathBuf, String> {
        let workdir = &self.task.workdir;
        if workdir.is_empty() {
            return Ok(self.checkout.to_path_buf());
        }
        let dir = self.checkout.join(workdir);
        match tokio::fs::metadata(&dir).await {
            Ok(m) if m.is_dir() => Ok(dir),
            Ok(_) => Err(format!("workdir {}: {} is not a directory", quote(workdir), dir.display())),
            Err(_) => Err(format!("workdir {}: {} does not exist", quote(workdir), dir.display())),
        }
    }

    /// The agent a step or branch runs, as its reference and record; the
    /// error is the bare cause.
    pub(crate) fn agent_for(&self, step: &Step) -> Result<(String, config::Agent), String> {
        let agent_ref = self.cfg.step_agent_ref(self.workflow, step);
        let Some(agent) = self.cfg.resolve_agent(&agent_ref) else {
            if agent_ref.contains(':') {
                return Err(not_supported("agent variants"));
            }
            return Err(config::no_agent_configured(&agent_ref));
        };
        Ok((agent_ref, agent.clone()))
    }

    /// Runs one headless spawn for the step or branch `name`: writes its
    /// prompt file, logs the region header to `log`, streams output into
    /// `log` and reads the result.
    /// The error is the bare cause.
    pub(crate) async fn spawn(&self, run: Spawned<'_>, cancel: &CancellationToken) -> Result<SpawnEnd, String> {
        let Spawned { name, agent_ref, agent, prompt_text, timeout, idle_timeout, log, raw_output, session_id, purpose } = run;
        let dot = self.checkout.join(instance::PROJECT_DIR);
        let prompt_file = dot.join(format!("step-prompt-{name}.txt"));
        let result_file = dot.join(format!("step-result-{name}.txt"));
        tokio::fs::write(&prompt_file, &prompt_text)
            .await
            .map_err(|e| format!("failed to write prompt file: {e}"))?;
        match tokio::fs::remove_file(&result_file).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("failed to remove result file: {e}"));
            }
            _ => {}
        }
        let raw_stream = self.raw_stream(log, name);
        match tokio::fs::remove_file(&raw_stream).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("failed to remove raw stream file: {e}"));
            }
            _ => {}
        }
        let cwd = self.start_dir().await?;

        let region = log.len().await;
        let iteration = if self.task.loop_iteration > 0 {
            format!(" [iteration {}]", self.task.loop_iteration)
        } else {
            String::new()
        };
        let mut header = vec![
            format!("{} === Step: {name} (task #{}){iteration} ===", stamp(), self.task.id),
            format!("{} Prompt:", stamp()),
        ];
        header.extend(prompt_text.split('\n').map(|l| format!("{}   {l}", stamp())));
        header.push(String::new());
        self.write_to(log, &header).await;
        // Only the shared live stream carries a branch's tag; its own log keeps the plain region
        // layout.
        let tag = (log.path != self.tlog.path).then_some(name);
        self.emit(tag, header).await;

        let mut env = self.env(name, &agent_ref, &agent.env, &prompt_file, &result_file);
        env.insert("SAKUSEN_RAW_STREAM".to_owned(), raw_stream.to_string_lossy().into_owned());
        env.insert("SAKUSEN_PURPOSE".to_owned(), purpose.to_owned());
        if let Some(session_id) = session_id {
            env.insert("SAKUSEN_SESSION_ID".to_owned(), session_id);
        }
        let spawn = Spawn {
            command: agent.command.clone(),
            cwd,
            env,
            raw_output,
            timeout,
            idle_timeout,
            activity_files: vec![raw_stream.clone(), result_file.clone()],
            reported: Some((raw_stream, result_file.clone())),
        };
        let (tx, mut rx) = mpsc::channel::<Event>(256);
        let mut recorded = false;
        let recorded_flag = &mut recorded;
        let forward = async {
            while let Some(event) = rx.recv().await {
                let line = match event {
                    Event::Started { pid, pgid } => {
                        *recorded_flag = self.record_agent(name, pid, pgid).await;
                        continue;
                    }
                    Event::Line(line) => line,
                    Event::ClockJump(d) => format!(
                        "Step {}: detected clock jump of {} (sleep?); resetting idle timer",
                        quote(name),
                        duration::format(Duration::from_secs(d.as_secs().saturating_add(u64::from(d.subsec_millis() >= 500))))
                    ),
                    Event::Idle(d) => format!(
                        "Step {}: no agent output for {} (idle timeout); stopping agent",
                        quote(name),
                        duration::format(d)
                    ),
                };
                let line = format!("{} {line}", stamp());
                self.write_to(log, std::slice::from_ref(&line)).await;
                self.emit(tag, vec![line]).await;
            }
        };
        let (outcome, ()) = tokio::join!(headless::run(spawn, tx, cancel.clone()), forward);
        // The record goes on every return path, after the group is stopped and reaped.
        if recorded {
            self.forget_agent(name).await;
        }
        let (code, tail) = match outcome? {
            Outcome::Cancelled => return Ok(SpawnEnd::Cancelled),
            Outcome::TimedOut => return Ok(SpawnEnd::TimedOut(timeout)),
            Outcome::IdleTimedOut => return Ok(SpawnEnd::IdleTimedOut { idle: idle_timeout, region }),
            Outcome::Exited { code, tail } => (code, tail),
            // A reported turn ends cleanly; its result is in the file.
            Outcome::Reported => (0, Vec::new()),
        };
        self.write_to(log, &[format!("{} === Step {name} finished (exit={code}) ===", stamp())])
            .await;
        let from_file = tokio::fs::read_to_string(&result_file).await.unwrap_or_default();
        let mut result = from_file.trim().to_owned();
        if result.is_empty() {
            result = tail.join("\n").trim().to_owned();
        }
        Ok(SpawnEnd::Exited { code, region, result })
    }

    /// Records the agent of step or branch `name` for restart recovery; a failure is only logged
    /// and the step runs unrecorded.
    async fn record_agent(&self, name: &str, pid: u32, pgid: u32) -> bool {
        let id = self.task.id;
        let Some(start_time) = exec::process::start_time(pid).await else {
            (self.ctx.log)(&format!(
                "Warning: task #{id}: failed to record agent process for step {}: cannot read its start time",
                quote(name)
            ));
            return false;
        };
        let record = store::AgentProcess {
            task_id: id,
            step_name: name.to_owned(),
            pid: i64::from(pid),
            pgid: i64::from(pgid),
            start_time,
        };
        match self.ctx.store.record_agent_process(record).await {
            Ok(()) => true,
            Err(e) => {
                (self.ctx.log)(&format!(
                    "Warning: task #{id}: failed to record agent process for step {}: {e}",
                    quote(name)
                ));
                false
            }
        }
    }

    async fn forget_agent(&self, name: &str) {
        let id = self.task.id;
        if let Err(e) = self.ctx.store.delete_agent_process(id, name.to_owned()).await {
            (self.ctx.log)(&format!(
                "Warning: task #{id}: failed to forget agent process for step {}: {e}",
                quote(name)
            ));
        }
    }

    /// The raw stream file of step or branch `name`, beside its log: the task log, or a branch's
    /// own.
    pub(crate) fn raw_stream(&self, log: &TaskLog, name: &str) -> PathBuf {
        log.path.parent().unwrap_or(self.root).join(format!("raw-{name}.jsonl"))
    }

    /// The record of the step's last idle-timed-out output, beside the
    /// task log.
    fn idle_record(&self) -> PathBuf {
        self.tlog
            .path
            .parent()
            .unwrap_or(self.root)
            .join(format!("idle-{}.txt", self.step.name))
    }

    /// Whether this idle-timed-out run, an automatic retry, produced the same output as the step's
    /// previous idle-timed-out run; records this run's output for the next comparison.
    async fn idle_repeated(&self, region: u64) -> bool {
        let lines = self.tlog.tail_from(region, usize::MAX).await;
        // Stamps differ from run to run; the text after them is the output.
        let output: Vec<&str> = lines
            .iter()
            .map(|l| match (l.starts_with('['), l.find("] ")) {
                (true, Some(i)) => l.get(i.saturating_add(2)..).unwrap_or_default(),
                _ => l.as_str(),
            })
            .collect();
        let output = output.join("\n");
        let path = self.idle_record();
        let previous = tokio::fs::read_to_string(&path).await.ok();
        if let Err(e) = tokio::fs::write(&path, &output).await {
            (self.ctx.log)(&format!(
                "Warning: failed to record idle output for task #{}: {e}",
                self.task.id
            ));
        }
        self.task.step_attempts > 0 && previous.as_deref() == Some(output.as_str())
    }

    /// Records this attempt's failure class; a failed write is only logged.
    async fn set_class(&self, class: Class) {
        if let Err(e) = self.ctx.store.set_failure_class(self.task.id, class.as_str().to_owned()).await {
            (self.ctx.log)(&format!(
                "Warning: failed to record the failure class of task #{}: {e}",
                self.task.id
            ));
        }
    }

    /// Runs the step. `Ok(None)` means the run was cancelled; otherwise
    /// the result text, for [`StepRun::capture`].
    async fn run(&self, cancel: &CancellationToken) -> Result<Option<String>, String> {
        let step = self.step;
        let (agent_ref, agent) = self.agent_for(step).map_err(|e| self.fail(&e))?;
        let timeout = step_timeout(&step.timeout);
        let prompt_text = self.render_prompt(step, &mut self.vars().await).await.map_err(|e| format!("step {}: {e}", quote(&step.name)))?;
        let spawned = Spawned {
            name: &step.name,
            agent_ref,
            agent,
            prompt_text,
            timeout,
            idle_timeout: self.cfg.step_idle_timeout(self.workflow, step),
            log: self.tlog,
            raw_output: self.checkout.join(".sakusen-output.log"),
            session_id: None,
            purpose: "step",
        };
        let max_resumes = self.cfg.step_retry(self.workflow, step).max_resumes;
        let (code, region, result) = match self
            .spawn_session(spawned, max_resumes, cancel)
            .await
            .map_err(|e| self.fail(&e))?
        {
            SpawnEnd::Cancelled => return Ok(None),
            SpawnEnd::TimedOut(timeout) => {
                self.set_class(Class::Timeout).await;
                return Err(self.fail(&format!(
                    "step timed out after {}: context deadline exceeded",
                    duration::format(timeout)
                )));
            }
            SpawnEnd::IdleTimedOut { idle, region } => {
                self.set_class(Class::Transient).await;
                let mut message = self.fail(&format!(
                    "no agent output for {}: idle timeout",
                    duration::format(idle)
                ));
                if self.idle_repeated(region).await {
                    message.push_str(failure::IDLE_REPEATED);
                }
                return Err(message);
            }
            SpawnEnd::Exited { code, region, result } => (code, region, result),
        };
        let raw = failure::read_raw_result(&self.raw_stream(self.tlog, &step.name)).await;
        if code != 0 {
            let mut message = format!("step {} exited with code {code}", quote(&step.name));
            let tail = self.tlog.tail_from(region, ERROR_TAIL_LINES).await.join("\n");
            if !tail.is_empty() {
                message.push('\n');
                message.push_str(&tail);
            }
            let f = classify_step(code, &tail, &result, raw.as_ref());
            // The requeue re-reads the reason from this message, so a
            // retryable match found only in the result travels with it.
            if f.class != Class::Permanent && !f.reason.is_empty() && !message.contains(&f.reason) {
                message.push('\n');
                message.push_str(&f.reason);
            }
            self.set_class(f.class).await;
            return Err(message);
        }
        // An exit 0 whose result is an error fails the step and never becomes its context.
        if failure::exit_zero_error_result(&result, raw.as_ref()) {
            let f = classify_step(code, "", &result, raw.as_ref());
            self.set_class(f.class).await;
            return Err(format!("step {} returned an error result: {}", quote(&step.name), f.reason));
        }
        if result.is_empty() && !step.human {
            let base = self.task.worktree.then(|| base_branch(self.task, self.cfg));
            match exec::git::has_changes(self.checkout, base.as_deref()).await {
                Ok(false) => {
                    return Err(format!(
                        "step {} exited successfully but produced no output or code changes",
                        quote(&step.name)
                    ));
                }
                Ok(true) => {}
                Err(e) => (self.ctx.log)(&format!(
                    "Warning: failed to check changes for task #{}: {e}",
                    self.task.id
                )),
            }
        }
        Ok(Some(result))
    }

    /// The step's own loop, else the first loop whose goto range holds this step.
    fn enclosing_loop(&self) -> Option<&LoopSpec> {
        if let Some(spec) = &self.step.loop_spec {
            return Some(spec);
        }
        let steps = &self.workflow.steps;
        steps.iter().enumerate().find_map(|(end, s)| {
            let spec = s.loop_spec.as_ref()?;
            let start = steps.iter().position(|g| g.name == spec.goto)?;
            (start <= self.index && self.index <= end).then_some(spec)
        })
    }

    /// Evaluates the step's loop once it has completed and returns the index of the next step to
    /// run.
    async fn after_loop(&self, spec: &LoopSpec, cancel: &CancellationToken) -> Result<usize, String> {
        let store = &self.ctx.store;
        let id = self.task.id;
        let name = &self.step.name;
        let iteration = self.task.loop_iteration;
        let passes = iteration.saturating_add(1);
        let max = spec.max_iterations;
        let capped = passes >= max;
        let fail_at_cap = capped && spec.fails_at_max();
        let mut again = !capped || fail_at_cap;
        // The form that decided and the exit command's output.
        let mut decided: (Option<&'static str>, Option<String>) = (None, None);
        if again && let Some(exit) = &spec.exit_condition {
            let (met, condition, tail) = self.exit_met(exit, cancel).await?;
            decided = (condition, tail);
            again = !met;
        }
        let verdict = match (again, capped) {
            _ if fail_at_cap && again => "fail",
            (true, _) => "continue",
            (false, true) if decided.0.is_none() => "max_iterations",
            (false, _) => "exit",
        };
        self.record_gate(verdict, decided.0, decided.1).await;
        if fail_at_cap && again {
            self.write_log(&[format!(
                "{} === Loop {} reached max_iterations ({max}) without meeting its exit condition ===",
                stamp(),
                quote(name)
            )])
            .await;
            return Err(format!(
                "loop on step {} reached max_iterations ({max}) without meeting its exit condition",
                quote(name)
            ));
        }
        if again {
            let target = self
                .workflow
                .steps
                .iter()
                .position(|s| s.name == spec.goto)
                .unwrap_or(self.index);
            // Groups in the range run in full on the next pass.
            let branches: Vec<String> = self
                .workflow
                .steps
                .iter()
                .take(self.index.saturating_add(1))
                .skip(target)
                .flat_map(Step::branch_names)
                .collect();
            if !branches.is_empty() {
                store.delete_steps(id, branches).await.map_err(|e| e.to_string())?;
            }
            store
                .set_loop_iteration(id, passes)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(target);
        }
        self.write_log(&[format!(
            "{} === Loop {} completed after {passes} iteration(s) (max {max}) ===",
            stamp(),
            quote(name)
        )])
        .await;
        store.set_loop_iteration(id, 0).await.map_err(|e| e.to_string())?;
        Ok(self.index.saturating_add(1))
    }

    /// Whether one of the exit forms matches, checked in order, with the last form checked and the
    /// exit command's output tail when it ran.
    async fn exit_met(
        &self,
        exit: &ExitCondition,
        cancel: &CancellationToken,
    ) -> Result<(bool, Option<&'static str>, Option<String>), String> {
        let mut condition = None;
        let store = &self.ctx.store;
        let id = self.task.id;
        if !exit.step_context_empty.is_empty() {
            let content = store
                .step_context(id, exit.step_context_empty.clone())
                .await
                .unwrap_or_default();
            condition = Some("step_context_empty");
            if content.trim().is_empty() {
                return Ok((true, condition, None));
            }
        }
        if !exit.step_context_contains.is_empty() {
            let content = store
                .step_context(id, exit.step_context_contains.clone())
                .await
                .unwrap_or_default();
            condition = Some("step_context_contains");
            if content.contains(&exit.marker) {
                return Ok((true, condition, None));
            }
        }
        if !exit.command.is_empty() {
            let (met, tail) = self.exit_command(exit, cancel).await?;
            return Ok((met, Some("command"), Some(tail)));
        }
        Ok((false, condition, None))
    }

    /// Forwards lines to the task's live output, tagged with `tag` when set.
    pub(crate) async fn emit(&self, tag: Option<&str>, lines: Vec<String>) {
        let lines = match tag {
            Some(tag) => lines.iter().map(|l| crate::live::tag_line(l, tag)).collect(),
            None => lines,
        };
        self.ctx.live.append(self.task.id, lines).await;
    }

    pub(crate) async fn write_log(&self, lines: &[String]) {
        self.write_to(self.tlog, lines).await;
    }

    pub(crate) async fn write_to(&self, log: &TaskLog, lines: &[String]) {
        if let Err(e) = log.raw(lines).await {
            (self.ctx.log)(&format!(
                "Warning: failed to write task log for task #{}: {e}",
                self.task.id
            ));
        }
    }
}
