//! Stop, retry and revert.

use crate::tasks::{project_config, task_info_with_project};
use domain::text::quote;
use domain::instance::Env;
use engine::scheduler::{Handle, StopMode, Stopping};
use proto::TaskInfo;
use std::path::PathBuf;
use std::time::Duration;
use store::{DropSessions, Store, Task};

/// How long a retry waits for the stopped run to unwind.
const RETRY_STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Stops a task's run without waiting. The reply reports the
/// status at that moment.
pub(crate) async fn stop(store: &Store, scheduler: &Handle, task_id: i64) -> Result<TaskInfo, String> {
    let stopping = scheduler
        .stop(task_id, StopMode::Fail)
        .await
        .map_err(|e| format!("failed to stop task: {e}"))?;
    if let Stopping::NotRunning = stopping {
        return Err("failed to stop task: agent not found".to_owned());
    }
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after stop: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}

/// Re-runs only finalization for a `merge-failed` task: the task moves to
/// `finalizing` with its error cleared, and a run that skips every step
/// finalizes it again.
pub(crate) async fn retry_merge(store: &Store, scheduler: &Handle, task_id: i64) -> Result<TaskInfo, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    let not_merge_failed = |status: domain::task::Status| {
        format!("task is not merge-failed (status: {status}); only merge-failed tasks can retry their merge")
    };
    if task.status != domain::task::Status::MergeFailed {
        return Err(not_merge_failed(task.status));
    }
    let moved = store
        .start_merge_retry(task_id)
        .await
        .map_err(|e| format!("failed to start merge retry: {e}"))?;
    if !moved {
        let now = store
            .get_task(task_id)
            .await
            .map_err(|e| format!("failed to get task: {e}"))?;
        return Err(not_merge_failed(now.status));
    }
    if let Err(e) = scheduler.start(task_id, false).await {
        // Nothing will finalize it: put it back where it was.
        let _restored = store.merge_failed(task_id, format!("failed to start merge retry: {e}")).await;
        return Err(format!("failed to start merge retry: {e}"));
    }
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after retry merge: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}

/// Reverts every commit a terminal task landed, newest first, in the project
/// root. The task itself is left as it was, so it can be reverted again.
pub(crate) async fn revert(store: &Store, task_id: i64) -> Result<TaskInfo, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    if !task.status.is_terminal() {
        return Err(format!(
            "task must be completed or failed to revert (status: {})",
            task.status
        ));
    }
    if task.commits.is_empty() {
        return Err("no commits found for this task".to_owned());
    }
    let project = store
        .get_project(task.project_id)
        .await
        .map_err(|e| format!("failed to get project context: {e}"))?;
    exec::git::revert_commits(&PathBuf::from(&project.path), &task.commits)
        .await
        .map_err(|e| format!("failed to revert commits: {e}"))?;
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after revert: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}

/// Stops the run and waits for it to unwind, so nothing from it lands after
/// the reset.
async fn stop_for_retry(scheduler: &Handle, id: i64) -> Result<(), String> {
    let stopping = scheduler
        .stop(id, StopMode::Quiet)
        .await
        .map_err(|e| format!("task #{id}: failed to stop previous run: {e}"))?;
    if let Stopping::Cancelled(done) = stopping
        && tokio::time::timeout(RETRY_STOP_TIMEOUT, done).await.is_err()
    {
        return Err(format!("task #{id}: previous run is still stopping; retry again"));
    }
    Ok(())
}

/// The workflow a task runs: its stored snapshot, else a live lookup.
async fn task_workflow(store: &Store, env: &Env, task: &Task) -> Option<config::Workflow> {
    if let Some(version) = task.workflow_version {
        let text = store.workflow_version(version).await.ok()?;
        return config::Workflow::from_snapshot(&text).ok();
    }
    let project = store.get_project(task.project_id).await.ok()?;
    project_config(env, PathBuf::from(project.path))
        .await
        .and_then(|cfg| cfg.workflow(&task.workflow))
}

/// Resets a task for a retry, from its first step or from `step_name`.
pub(crate) async fn retry(
    store: &Store,
    env: &Env,
    scheduler: &Handle,
    task_id: i64,
    step_name: &str,
    resume: bool,
) -> Result<TaskInfo, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    if resume {
        let (workflow, index) = check_resume(store, env, &task, step_name).await?;
        // The stopped-at step keeps its session; later steps lose theirs
        // as in an ordinary retry.
        let names = retry_step_names(store, task_id, &workflow, index).await;
        let later = names.iter().skip(1).cloned().collect();
        stop_for_retry(scheduler, task_id).await?;
        store
            .reset_for_retry(
                task_id,
                i64::try_from(index).unwrap_or(0),
                Some(names),
                DropSessions::Steps(later),
            )
            .await
            .map_err(|e| format!("failed to reset task: {e}"))?;
        let task = store
            .get_task(task_id)
            .await
            .map_err(|e| format!("failed to load task after retry: {e}"))?;
        return Ok(task_info_with_project(store, &task).await);
    }
    let mut drop_steps = None;
    let mut index = 0;
    if !step_name.is_empty() {
        let workflow = task_workflow(store, env, &task)
            .await
            .ok_or_else(|| format!("workflow {} not found", quote(&task.workflow)))?;
        let Some(found) = workflow.steps.iter().position(|s| s.name == step_name) else {
            // A branch is retried through its group.
            if let Some(group) = workflow
                .steps
                .iter()
                .find(|s| s.branch_names().iter().any(|b| b == step_name))
            {
                return Err(format!(
                    "step {} is a branch of parallel group {}; retry the group",
                    quote(step_name),
                    quote(&group.name)
                ));
            }
            return Err(format!(
                "step {} not found in workflow {}",
                quote(step_name),
                quote(&task.workflow)
            ));
        };
        // Naming the first step is a full reset, except that a
        // group there keeps its completed branches, as anywhere else.
        let group_first = workflow.steps.first().is_some_and(|s| s.parallel.is_some());
        if found > 0 || group_first {
            index = found;
            drop_steps = Some(retry_step_names(store, task_id, &workflow, found).await);
        }
    }
    stop_for_retry(scheduler, task_id).await?;
    let step_index = i64::try_from(index).unwrap_or(0);
    let sessions = match &drop_steps {
        None => DropSessions::All,
        Some(names) => DropSessions::Steps(names.clone()),
    };
    store
        .reset_for_retry(task_id, step_index, drop_steps, sessions)
        .await
        .map_err(|e| format!("failed to reset task: {e}"))?;
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after retry: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}

/// The checks a resume retry makes before anything is stopped or reset.
/// Returns the workflow and the stopped-at step's position.
async fn check_resume(
    store: &Store,
    env: &Env,
    task: &Task,
    step_name: &str,
) -> Result<(config::Workflow, usize), String> {
    let workflow = task_workflow(store, env, task)
        .await
        .ok_or_else(|| format!("workflow {} not found", quote(&task.workflow)))?;
    let mut index = task.step_index;
    let len = i64::try_from(workflow.steps.len()).unwrap_or(i64::MAX);
    // A dynamic task's cursor moves past its last step when the loop ends.
    if index == len && task.workflow.starts_with("dynamic:") {
        index -= 1;
    }
    let position = usize::try_from(index).ok();
    let step = position
        .and_then(|i| workflow.steps.get(i))
        .ok_or_else(|| {
            format!(
                "task #{} is not stopped at a step of workflow {} (step_index {index}); resume is not possible",
                task.id,
                quote(&task.workflow)
            )
        })?;
    if !step_name.is_empty() && step_name != step.name {
        return Err(format!(
            "resume retry must target the step the task stopped at ({}), got {}",
            quote(&step.name),
            quote(step_name)
        ));
    }
    if step.parallel.is_some() {
        return Err(format!(
            "step {} is a parallel group; resume is not supported for groups",
            quote(&step.name)
        ));
    }
    if step.kind == config::StepKind::Fanout {
        return Err(format!(
            "step {} is a fanout step; resume is not supported for fanouts",
            quote(&step.name)
        ));
    }
    if let Ok(project) = store.get_project(task.project_id).await
        && let Some(cfg) = project_config(env, PathBuf::from(project.path)).await
        && cfg.step_is_tmux(&workflow, step)
    {
        return Err(format!(
            "step {} runs a tmux-mode agent; resume is only supported for headless steps",
            quote(&step.name)
        ));
    }
    let position = position.unwrap_or(0);
    Ok((workflow, position))
}

/// The records a retry from step `from` drops: that step and every later
/// one, each with its branch records. A group at `from` keeps its completed
/// branches; later groups lose all of theirs.
async fn retry_step_names(store: &Store, task_id: i64, workflow: &config::Workflow, from: usize) -> Vec<String> {
    let rows = store.step_rows(task_id).await.unwrap_or_default();
    let mut names = Vec::new();
    for (i, step) in workflow.steps.iter().enumerate().skip(from) {
        names.push(step.name.clone());
        for branch in step.branch_names() {
            let completed = rows.get(&branch).is_some_and(|r| r.status == "completed");
            if i == from && completed {
                continue;
            }
            names.push(branch);
        }
    }
    names
}
