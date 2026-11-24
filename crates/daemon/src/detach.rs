//! Detach a task's worktree branch and reattach it.

use crate::log::Log;
use crate::tasks::task_info_with_project;
use domain::task::Status;
use proto::TaskInfo;
use std::path::PathBuf;
use store::{Store, Task};

async fn load_worktree_task(store: &Store, task_id: i64) -> Result<Task, String> {
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to get task: {e}"))?;
    if !task.worktree || task.worktree_path.is_empty() {
        return Err("task does not have a worktree".to_owned());
    }
    Ok(task)
}

/// Puts the task's worktree on a detached HEAD so its branch can be checked
/// out elsewhere; the status is left as it is.
pub(crate) async fn detach(store: &Store, task_id: i64) -> Result<TaskInfo, String> {
    let task = load_worktree_task(store, task_id).await?;
    if matches!(
        task.status,
        Status::Running
            | Status::Init
            | Status::Pending
            | Status::Finalizing
            | Status::Summarizing
            | Status::SummarizingStep
            | Status::ResolvingConflicts
    ) {
        return Err(format!("cannot detach while agent is active (status: {})", task.status));
    }
    if task.worktree_detached {
        return Err("worktree branch is already detached".to_owned());
    }
    exec::git::detach_head(&PathBuf::from(&task.worktree_path))
        .await
        .map_err(|e| format!("failed to detach worktree HEAD: {e}"))?;
    store
        .set_worktree_detached(task.id, true)
        .await
        .map_err(|e| format!("failed to update detached state: {e}"))?;
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after detach: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}

/// Returns the task's worktree to its branch. The project root first moves
/// to the default branch, in case it holds the task's branch; a failure
/// there is only logged.
pub(crate) async fn attach(store: &Store, log: &Log, task_id: i64) -> Result<TaskInfo, String> {
    let task = load_worktree_task(store, task_id).await?;
    if !task.worktree_detached {
        return Err("worktree branch is not detached".to_owned());
    }
    if let Ok(project) = store.get_project(task.project_id).await {
        let root = PathBuf::from(&project.path);
        let default = exec::git::default_branch(&root).await;
        if let Err(e) = exec::git::checkout(&root, &default).await {
            log.line(&format!(
                "Warning: failed to checkout {default} on root before reattach: {e}"
            ));
        }
    }
    exec::git::checkout(&PathBuf::from(&task.worktree_path), &task.branch)
        .await
        .map_err(|e| format!("failed to reattach branch: {e}"))?;
    store
        .set_worktree_detached(task.id, false)
        .await
        .map_err(|e| format!("failed to update detached state: {e}"))?;
    let task = store
        .get_task(task_id)
        .await
        .map_err(|e| format!("failed to load task after attach: {e}"))?;
    Ok(task_info_with_project(store, &task).await)
}
