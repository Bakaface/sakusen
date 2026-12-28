//! Parallel groups on the task's shared worktree.
//!
//! The branches of one group run concurrently inside the task's run, as futures polled together: no
//! spawned task outlives the group. An isolated group (`isolation: worktree`) gives each branch its
//! own worktree `<task worktree>-<name>` on git branch `<task branch>-<name>`, forked from the task
//! worktree's HEAD and committed on success; both survive retries. Each isolated branch holds a
//! worker slot while it runs; branch lines reach the live output stream tagged `[<branch>]`.
//! `summarize_chat` passes run after the join, one at a time.

use crate::capture;
use crate::prompt;
use crate::run::{SpawnEnd, Spawned, StepRun, step_timeout};
use crate::tasklog::{TaskLog, stamp};
use config::{Step, Workflow};
use domain::duration;
use domain::text::quote;
use domain::instance;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Poll;
use store::Task;
use tokio_util::sync::CancellationToken;

/// Log lines of a failed branch appended to the group error.
const BRANCH_TAIL_LINES: usize = 20;

/// The reason a branch cut short by its siblings or a stop reports.
const CANCELLED: &str = "cancelled";

/// One branch after the join.
struct Outcome {
    name: String,
    agent: String,
    /// Empty when the branch completed.
    fail_reason: String,
    /// The branch's agent failed it through `fail_step`.
    self_failed: bool,
    output: String,
    /// The branch ran in this pass (not reused from an earlier one).
    ran: bool,
    /// The branch published its own output while running.
    manual: bool,
    /// The branch's result text.
    result: String,
}

/// Polls every future to completion together and returns their outputs in
/// order.
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (future, slot) in futures.iter_mut().zip(outputs.iter_mut()) {
            if slot.is_none() {
                match future.as_mut().poll(cx) {
                    Poll::Ready(v) => *slot = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending { Poll::Pending } else { Poll::Ready(()) }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

/// Where an isolated branch's worktree lives: a sibling of the task's.
pub(crate) fn branch_worktree(task_worktree: &str, name: &str) -> String {
    format!("{task_worktree}-{name}")
}

/// The git branch an isolated branch commits to.
pub(crate) fn branch_git_branch(task_branch: &str, name: &str) -> String {
    format!("{task_branch}-{name}")
}

/// Every branch of every isolated group, in definition order.
pub(crate) fn isolated_branch_names(workflow: &Workflow) -> Vec<String> {
    workflow
        .steps
        .iter()
        .filter(|s| s.parallel.as_ref().is_some_and(|p| p.is_isolated()))
        .flat_map(|s| s.effective_branches().into_iter().map(|b| b.name))
        .collect()
}

/// Each isolated branch's name, worktree path and git branch, for a task with a worktree; empty
/// otherwise.
pub fn isolated_branch_worktrees(workflow: &Workflow, task: &Task) -> Vec<(String, String, String)> {
    if !task.worktree || task.worktree_path.is_empty() {
        return Vec::new();
    }
    isolated_branch_names(workflow)
        .into_iter()
        .map(|name| {
            let path = branch_worktree(&task.worktree_path, &name);
            let branch = branch_git_branch(&task.branch, &name);
            (name, path, branch)
        })
        .collect()
}

/// `{{branches.<name>.branch}}` and `{{branches.<name>.worktree}}` for the isolated branches;
/// others, and a task with no worktree, render empty.
pub(crate) fn set_branch_vars(vars: &mut prompt::Vars, workflow: &Workflow, task: &Task) {
    if !task.worktree || task.worktree_path.is_empty() {
        return;
    }
    for name in isolated_branch_names(workflow) {
        vars.set(&format!("branches.{name}.branch"), branch_git_branch(&task.branch, &name));
        vars.set(&format!("branches.{name}.worktree"), branch_worktree(&task.worktree_path, &name));
    }
}

/// Removes the task's isolated branch worktrees, and their git branches unless the task checked out
/// an existing branch, using its stored workflow. A task with no stored workflow has none to find.
pub async fn remove_task_isolated_branches(store: &store::Store, root: &Path, task: &Task, log: &(dyn Fn(&str) + Sync)) {
    let Some(version) = task.workflow_version else {
        return;
    };
    let workflow = match store.workflow_version(version).await {
        Ok(text) => Workflow::from_snapshot(&text),
        Err(e) => Err(e.to_string()),
    };
    match workflow {
        Ok(workflow) => remove_isolated_branches(root, &workflow, task, task.checkout_branch.is_empty(), log).await,
        Err(e) => log(&format!("Warning: failed to read the workflow of task #{}: {e}", task.id)),
    }
}

/// Removes the worktree of every isolated branch of the task and, when `delete_branches`, their git
/// branches. Paths derive from the workflow and the task alone; failures are only logged.
async fn remove_isolated_branches(root: &Path, workflow: &Workflow, task: &Task, delete_branches: bool, log: &(dyn Fn(&str) + Sync)) {
    let names = isolated_branch_names(workflow);
    if names.is_empty() || task.worktree_path.is_empty() {
        return;
    }
    for name in &names {
        let path = PathBuf::from(branch_worktree(&task.worktree_path, name));
        if !path.exists() {
            continue;
        }
        if let Err(e) = exec::git::remove_worktree(root, &path).await {
            log(&format!("Warning: failed to remove branch worktree {}: {e}", path.display()));
        }
    }
    if !delete_branches || task.branch.is_empty() {
        return;
    }
    for name in &names {
        let branch = branch_git_branch(&task.branch, name);
        if exec::git::branch_exists(root, &branch).await
            && let Err(e) = exec::git::delete_branch(root, &branch).await
        {
            log(&format!("Warning: failed to delete branch {branch}: {e}"));
        }
    }
}

/// The fixed aggregate format.
fn aggregate(outcomes: &[Outcome]) -> String {
    outcomes
        .iter()
        .map(|o| {
            let header = format!("## {} ({})", o.name, o.agent);
            let body = o.output.trim();
            if !o.fail_reason.is_empty() {
                format!("{header} (failed: {})", o.fail_reason)
            } else if body.is_empty() {
                format!("{header} (no output)")
            } else {
                format!("{header}\n\n{body}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A branch's log `<logs>/<id>/branch-<name>.log`.
fn branch_log(run: &StepRun<'_>, name: &str) -> TaskLog {
    TaskLog {
        path: instance::repo_logs_dir(run.root)
            .join(run.task.id.to_string())
            .join(format!("branch-{name}.log")),
    }
}

/// Runs the group at `run.step` and returns its aggregate output, or
/// `Ok(None)` when the task's run was cancelled.
pub(crate) async fn run_group(run: &StepRun<'_>, cancel: &CancellationToken) -> Result<Option<String>, String> {
    let group = run.step;
    let Some(parallel) = &group.parallel else {
        return Err(format!("step {} is not a parallel group", quote(&group.name)));
    };
    let isolated = parallel.is_isolated();
    // The fork point of every isolated branch: the task worktree's HEAD.
    let base_commit = if isolated {
        if !run.task.worktree {
            return Err(format!(
                "parallel group {}: isolation: worktree requires a worktree",
                quote(&group.name)
            ));
        }
        exec::git::head(run.checkout)
            .await
            .map_err(|e| format!("parallel group {}: {e}", quote(&group.name)))?
    } else {
        String::new()
    };
    let store = &run.ctx.store;
    let id = run.task.id;
    let branches = group.effective_branches();
    let rows = match store.step_rows(id).await {
        Ok(rows) => rows,
        Err(e) => {
            (run.ctx.log)(&format!(
                "Warning: failed to read step rows for parallel group {} of task #{id}: {e}",
                quote(&group.name)
            ));
            Default::default()
        }
    };

    // Completed branches are reused, never run again.
    let mut reused = Vec::new();
    let mut launched = Vec::new();
    for (j, b) in branches.iter().enumerate() {
        match rows.get(&b.name).filter(|r| r.status == "completed") {
            Some(row) => reused.push((j, row.output.clone())),
            None => launched.push(j),
        }
    }
    for &j in &launched {
        if let Some(b) = branches.get(j)
            && let Err(e) = store.start_step(id, b.name.clone()).await
        {
            (run.ctx.log)(&format!(
                "Warning: failed to create task step record for branch {}: {e}",
                quote(&b.name)
            ));
        }
    }
    let mut start = format!("=== parallel {}: started {} branches", group.name, launched.len());
    if !reused.is_empty() {
        start.push_str(&format!(" ({} previously completed, skipped)", reused.len()));
    }
    start.push_str(" ===");
    let start = vec![format!("{} {start}", stamp())];
    run.write_log(&start).await;
    run.emit(None, start).await;

    // Isolated worktrees are added one at a time, before any agent starts:
    // concurrent `git worktree add` calls race on the repository's locks.
    let mut provisioned: BTreeMap<usize, Result<(), String>> = BTreeMap::new();
    if isolated {
        for &j in &launched {
            if let Some(b) = branches.get(j) {
                let path = PathBuf::from(branch_worktree(&run.task.worktree_path, &b.name));
                let branch = branch_git_branch(&run.task.branch, &b.name);
                let made = exec::git::ensure_worktree_at(run.root, &path, &branch, &base_commit)
                    .await
                    .map(|_| ())
                    .map_err(|e| format!("worktree: {e}"));
                provisioned.insert(j, made);
            }
        }
    }

    let vars = run.vars().await;
    let group_cancel = cancel.child_token();
    let fail_fast = parallel.effective_require() == "all";
    // An isolated group keeps a branch's work even once enough succeeded,
    // so it cancels only when the threshold is out of reach.
    let max_failures = branches.len().saturating_sub(parallel.required_count());
    let failures = AtomicUsize::new(0);
    let futures: Vec<_> = launched
        .iter()
        .filter_map(|&j| branches.get(j).map(|b| (j, b)))
        .map(|(j, b)| {
            let vars = vars.clone();
            let group_cancel = &group_cancel;
            let failures = &failures;
            let provision = provisioned.remove(&j);
            async move {
                let outcome = match provision {
                    Some(made) => run_isolated_branch(run, b, vars, made, group_cancel).await,
                    None => run_branch(run, b, vars, group_cancel).await,
                };
                if !outcome.fail_reason.is_empty() {
                    let failed = failures.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                    if fail_fast || (isolated && failed > max_failures) {
                        group_cancel.cancel();
                    }
                }
                (j, outcome)
            }
        })
        .collect();
    let finished = join_all(futures).await;
    if cancel.is_cancelled() {
        return Ok(None);
    }

    let mut outcomes: Vec<Outcome> = branches
        .iter()
        .map(|b| Outcome {
            name: b.name.clone(),
            agent: run.cfg.step_agent_ref(run.workflow, b),
            fail_reason: String::new(),
            self_failed: false,
            output: String::new(),
            ran: false,
            manual: false,
            result: String::new(),
        })
        .collect();
    for (j, output) in reused {
        if let Some(o) = outcomes.get_mut(j) {
            o.output = output;
        }
    }
    for (j, outcome) in finished {
        if let Some(o) = outcomes.get_mut(j) {
            *o = outcome;
        }
    }

    summarize_branches(run, &branches, &mut outcomes, cancel).await;
    if cancel.is_cancelled() {
        return Ok(None);
    }

    let completed = outcomes.iter().filter(|o| o.fail_reason.is_empty()).count();
    let done = vec![format!(
        "{} === parallel {}: {completed}/{} succeeded ===",
        stamp(),
        group.name,
        outcomes.len()
    )];
    run.write_log(&done).await;
    run.emit(None, done).await;
    if completed < parallel.required_count() {
        let reasons: Vec<String> = outcomes
            .iter()
            .filter(|o| !o.fail_reason.is_empty())
            .map(|o| format!("{}: {}", o.name, o.fail_reason))
            .collect();
        let mut message = format!(
            "parallel group {}: {completed}/{} branches succeeded (require {}): {}",
            quote(&group.name),
            outcomes.len(),
            parallel.effective_require(),
            reasons.join(", ")
        );
        // The first real failure's log; a cancelled branch only when no
        // other failed.
        let failed = || outcomes.iter().filter(|o| !o.fail_reason.is_empty());
        let pick = failed()
            .find(|o| o.fail_reason != CANCELLED)
            .or_else(|| failed().next());
        if let Some(o) = pick {
            let tail = branch_log(run, &o.name).tail_from(0, BRANCH_TAIL_LINES).await;
            if !tail.is_empty() {
                message.push('\n');
                message.push_str(&tail.join("\n"));
            }
        }
        if classified(&outcomes) {
            run.set_class(crate::run::classify_step(0, &message, "", None).class).await;
        }
        return Err(message);
    }
    Ok(Some(aggregate(&outcomes)))
}

/// Whether a failed group records a failure class: not when a branch's agent failed it through
/// `fail_step`, so such a group is never retried automatically.
fn classified(outcomes: &[Outcome]) -> bool {
    !outcomes.iter().any(|o| o.self_failed)
}

/// The `summarize_chat` passes of the branches that completed in this pass, one at a time under a
/// single summarizing status change. A summary replaces the branch output; a failure or an empty
/// summary keeps it.
async fn summarize_branches(run: &StepRun<'_>, branches: &[Step], outcomes: &mut [Outcome], cancel: &CancellationToken) {
    let pending: Vec<usize> = outcomes
        .iter()
        .enumerate()
        .filter(|(j, o)| {
            o.ran
                && o.fail_reason.is_empty()
                && branches.get(*j).is_some_and(|b| b.effective_strategy() == "summarize_chat")
        })
        .map(|(j, _)| j)
        .collect();
    if pending.is_empty() {
        return;
    }
    let id = run.task.id;
    let vars = run.vars().await;
    let single = run.workflow.steps.len() == 1;
    capture::summarizing(run.ctx, id, single, async {
        for j in pending {
            let (Some(branch), Some(out)) = (branches.get(j), outcomes.get_mut(j)) else {
                continue;
            };
            if out.manual {
                continue;
            }
            let content = tokio::fs::read_to_string(&branch_log(run, &branch.name).path)
                .await
                .unwrap_or_default();
            let chat = capture::step_agent_output(&content, &branch.name);
            if chat.is_empty() || !capture::should_summarize(&chat, &out.result, false) {
                continue;
            }
            let summary = capture::Summary { cfg: run.cfg, task: run.task, root: run.root, step: branch, vars: &vars };
            let text = match summary.run(&chat, cancel).await {
                Ok(text) => text,
                Err(e) => {
                    (run.ctx.log)(&format!(
                        "Warning: summarize_chat failed for branch {} of task #{id}: {e}",
                        quote(&branch.name)
                    ));
                    continue;
                }
            };
            if text.is_empty() {
                continue;
            }
            if let Err(e) = run.ctx.store.set_completed_step_output(id, branch.name.clone(), text.clone()).await {
                (run.ctx.log)(&format!(
                    "Warning: failed to update branch {} output after summarize_chat: {e}",
                    quote(&branch.name)
                ));
                continue;
            }
            out.output = text;
        }
    })
    .await;
}

/// Runs one isolated branch in its own worktree: populates it as a task worktree is, runs the agent
/// there and commits a success.
async fn run_isolated_branch(
    run: &StepRun<'_>,
    branch: &Step,
    vars: prompt::Vars,
    provisioned: Result<(), String>,
    cancel: &CancellationToken,
) -> Outcome {
    // A worker slot is held for the branch's whole run; a cancellation while waiting fails it.
    let id = run.task.id;
    if run.ctx.slots.acquire(id, cancel).await.is_err() {
        return fail_branch(run, branch, CANCELLED.to_owned()).await;
    }
    let outcome = run_isolated_branch_held(run, branch, vars, provisioned, cancel).await;
    run.ctx.slots.release(id).await;
    outcome
}

async fn run_isolated_branch_held(
    run: &StepRun<'_>,
    branch: &Step,
    vars: prompt::Vars,
    provisioned: Result<(), String>,
    cancel: &CancellationToken,
) -> Outcome {
    let mut task = run.task.clone();
    task.worktree_path = branch_worktree(&run.task.worktree_path, &branch.name);
    task.branch = branch_git_branch(&run.task.branch, &branch.name);
    let checkout = PathBuf::from(&task.worktree_path);
    let populated = match provisioned {
        Ok(()) => crate::run::populate(run.ctx, run.cfg, run.workflow, run.root, &checkout, &task, cancel).await,
        Err(e) => Err(e),
    };
    let images = match populated {
        Ok(Some(images)) => images,
        Ok(None) => return fail_branch(run, branch, CANCELLED.to_owned()).await,
        Err(e) => return fail_branch(run, branch, e).await,
    };
    let branch_run = StepRun { task: &task, checkout: &checkout, images: &images, ..*run };
    let commit = |id: i64| format!("sakusen: task #{id} branch {}", branch.name);
    run_branch_with(&branch_run, branch, vars, cancel, Some(commit(run.task.id))).await
}

/// Marks a branch failed before it ran.
async fn fail_branch(run: &StepRun<'_>, branch: &Step, reason: String) -> Outcome {
    let id = run.task.id;
    if let Err(e) = run.ctx.store.fail_step(id, branch.name.clone(), None).await {
        (run.ctx.log)(&format!(
            "Warning: failed to mark branch {} failed for task #{id}: {e}",
            quote(&branch.name)
        ));
    }
    Outcome {
        name: branch.name.clone(),
        agent: run.cfg.step_agent_ref(run.workflow, branch),
        fail_reason: reason,
        self_failed: false,
        output: String::new(),
        ran: true,
        manual: false,
        result: String::new(),
    }
}

/// Runs one branch and records its outcome on its step record. A failure
/// is data for the join, never an error.
async fn run_branch(run: &StepRun<'_>, branch: &Step, vars: prompt::Vars, cancel: &CancellationToken) -> Outcome {
    run_branch_with(run, branch, vars, cancel, None).await
}

/// As `run_branch`; `commit` is the message a success is committed with in
/// the branch's own worktree.
async fn run_branch_with(
    run: &StepRun<'_>,
    branch: &Step,
    mut vars: prompt::Vars,
    cancel: &CancellationToken,
    commit: Option<String>,
) -> Outcome {
    let store = &run.ctx.store;
    let id = run.task.id;
    let mut out = Outcome {
        name: branch.name.clone(),
        agent: run.cfg.step_agent_ref(run.workflow, branch),
        fail_reason: String::new(),
        self_failed: false,
        output: String::new(),
        ran: true,
        manual: false,
        result: String::new(),
    };
    let mut result = branch_result(run, branch, &mut vars, cancel).await;
    if let (Ok(BranchEnd::Done(_)), Some(message)) = (&result, &commit)
        && let Err(e) = exec::git::commit_all(run.checkout, message).await
    {
        result = Err(format!("commit: {e}"));
    }
    let reason = match result {
        Ok(BranchEnd::Done(result)) => {
            // A non-blank value the branch published wins.
            let manual = store
                .step_output_in(id, branch.name.clone(), "running")
                .await
                .ok()
                .flatten()
                .filter(|v| !v.trim().is_empty());
            out.manual = manual.is_some();
            out.result = result.clone();
            let output = manual.or_else(|| {
                (branch.summarization_strategy != "none" && !result.is_empty()).then_some(result)
            });
            out.output = output.clone().unwrap_or_default();
            if let Err(e) = store.complete_step(id, branch.name.clone(), output).await {
                (run.ctx.log)(&format!(
                    "Warning: failed to complete task step record for branch {}: {e}",
                    quote(&branch.name)
                ));
            }
            return out;
        }
        Ok(BranchEnd::Reported(reason)) => {
            out.self_failed = true;
            crate::messages::branch_reported_failure(&reason)
        }
        Err(reason) => reason,
    };
    if let Err(e) = store.fail_step(id, branch.name.clone(), None).await {
        (run.ctx.log)(&format!(
            "Warning: failed to mark branch {} failed for task #{id}: {e}",
            quote(&branch.name)
        ));
    }
    out.fail_reason = reason;
    out
}

/// How a branch's agent run ended when it did not fail outright.
enum BranchEnd {
    /// The branch's result text.
    Done(String),
    /// The reason the branch's agent gave through `fail_step`.
    Reported(String),
}

/// The branch's end, or its failure reason.
async fn branch_result(
    run: &StepRun<'_>,
    branch: &Step,
    vars: &mut prompt::Vars,
    cancel: &CancellationToken,
) -> Result<BranchEnd, String> {
    let (agent_ref, agent) = run.agent_for(branch)?;
    vars.set("branch.name", branch.name.clone());
    vars.set("branch.agent", agent_ref.clone());
    let prompt_text = run.render_prompt(branch, vars).await?;
    let log = branch_log(run, &branch.name);
    let spawned = Spawned {
        name: &branch.name,
        agent_ref,
        agent,
        prompt_text,
        timeout: step_timeout(&branch.timeout),
        idle_timeout: run.cfg.step_idle_timeout(run.workflow, branch),
        log: &log,
        raw_output: run
            .checkout
            .join(instance::PROJECT_DIR)
            .join(format!("output-{}.log", branch.name)),
        session_id: None,
        purpose: "step",
    };
    let max_resumes = run.cfg.step_retry(run.workflow, branch).max_resumes;
    let end = run.spawn_session(spawned, max_resumes, cancel).await?;
    if let SpawnEnd::Exited { .. } = end
        && let Some(reason) = run.reported_failure(&branch.name).await
    {
        return Ok(BranchEnd::Reported(reason));
    }
    match end {
        SpawnEnd::Cancelled => Err(CANCELLED.to_owned()),
        SpawnEnd::TimedOut(timeout) => Err(format!("timed out after {}", duration::format(timeout))),
        SpawnEnd::IdleTimedOut { idle } => Err(format!("idle timeout after {}", duration::format(idle))),
        SpawnEnd::Exited { code: 0, result, .. } => Ok(BranchEnd::Done(result)),
        SpawnEnd::Exited { code, .. } => Err(format!("exit {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(name: &str, fail: &str, output: &str) -> Outcome {
        Outcome {
            name: name.into(),
            agent: "stub".into(),
            fail_reason: fail.into(),
            self_failed: false,
            output: output.into(),
            ran: true,
            manual: false,
            result: String::new(),
        }
    }

    #[test]
    fn aggregate_renders_every_shape() {
        let got = aggregate(&[outcome("ok", "", "\n  OK\n"), outcome("bad", "exit 1", "x"), outcome("empty", "", " ")]);
        assert_eq!(got, "## ok (stub)\n\nOK\n\n## bad (stub) (failed: exit 1)\n\n## empty (stub) (no output)");
    }

    #[test]
    fn a_self_failed_branch_leaves_the_group_unclassified() {
        let plain = [outcome("a", "exit 1", ""), outcome("b", "", "ok")];
        assert!(classified(&plain));
        let mut reported = outcome("c", "reported failure: red", "");
        reported.self_failed = true;
        assert!(!classified(&[outcome("a", "exit 1", ""), reported]));
    }

    #[tokio::test]
    async fn join_all_keeps_order() {
        let futures: Vec<_> = [30u64, 0, 10]
            .into_iter()
            .map(|ms| async move {
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                ms
            })
            .collect();
        assert_eq!(join_all(futures).await, vec![30, 0, 10]);
    }
}
